#![forbid(unsafe_code)]
//! `worlds` — Independent Rust/WASM multi-world & portal manager for BeichenMC
//! with Multiverse-compatible `/mv` (`/worlds`) and `/mvp` commands.

use std::collections::{BTreeMap, HashMap};
use std::sync::LazyLock;

use beichen_plugin_bindings::Guest;
use beichen_plugin_bindings::bindings;
use beichen_plugin_bindings::bindings::beichenmc::plugin::commands::{CommandSender, SenderKind};
use beichen_plugin_bindings::bindings::beichenmc::plugin::events::{
    self, EntityRef, Event, EventKind, InteractAction,
};
use beichen_plugin_bindings::bindings::beichenmc::plugin::types::{
    BlockPos, ChatTarget, Difficulty, GameMode, Location, Priority, Vec3, WorldInfo,
};
use beichen_plugin_bindings::bindings::beichenmc::plugin::{
    clock, inventory, log, player, scheduler, server, storage, world,
};
use beichen_plugin_fmt::minimessage_to_json;
use parking_lot::Mutex;
use worlds_core::format::{PREFIX, escape_mm, format_help, format_portal_info, format_world_info};
use worlds_core::model::{
    SpawnPoint, WeatherMode, WorldConfig, WorldDifficulty, WorldEnvironment, WorldGameMode,
    is_animal_mob, is_monster_mob, normalize_world_key,
};
use worlds_core::portal::{BlockPos3, Portal, PortalDestination, PortalManager};
use worlds_core::storage::{
    deserialize_portals, deserialize_worlds, serialize_portals, serialize_worlds,
};

const WORLDS_FILE: &str = "worlds.yml";
const PORTALS_FILE: &str = "portals.yml";
const WAND_PDC_KEY: &str = "beichen_worlds_portal_wand";
/// Delay before enforcing world gamemode on join when `worlds.gamemode.bypass` is not yet
/// present, avoiding overwriting staff gamemodes while async permissions load.
const JOIN_GAMEMODE_RETRY_TICKS: u32 = 10;

#[derive(Default, Clone)]
struct PortalSelection {
    world: Option<String>,
    pos1: Option<BlockPos3>,
    pos2: Option<BlockPos3>,
}

struct Runtime {
    worlds: BTreeMap<String, WorldConfig>,
    portals: PortalManager,
    selections: HashMap<String, PortalSelection>,
    last_block: HashMap<String, (String, BlockPos3)>,
    portal_cooldowns: HashMap<String, i64>,
    player_worlds: HashMap<String, String>,
    /// One-shot deferred gamemode enforcement tasks (`task_id -> (player_uuid, world_id)`).
    pending_gamemode_checks: HashMap<u32, (String, String)>,
    dirty_worlds: bool,
    dirty_portals: bool,
}

impl Runtime {
    fn new() -> Self {
        Self {
            worlds: BTreeMap::new(),
            portals: PortalManager::new(),
            selections: HashMap::new(),
            last_block: HashMap::new(),
            portal_cooldowns: HashMap::new(),
            player_worlds: HashMap::new(),
            pending_gamemode_checks: HashMap::new(),
            dirty_worlds: false,
            dirty_portals: false,
        }
    }

    fn load_from_storage(&mut self) {
        if let Some(bytes) = storage::read_file(WORLDS_FILE) {
            if let Ok(raw) = std::str::from_utf8(&bytes) {
                match deserialize_worlds(raw) {
                    Ok(map) => self.worlds = map,
                    Err(e) => log::log(log::Level::Warn, &format!("worlds: {e}")),
                }
            }
        }
        if let Some(bytes) = storage::read_file(PORTALS_FILE) {
            if let Ok(raw) = std::str::from_utf8(&bytes) {
                match deserialize_portals(raw) {
                    Ok(pm) => self.portals = pm,
                    Err(e) => log::log(log::Level::Warn, &format!("worlds: {e}")),
                }
            }
        }
        self.dirty_worlds = false;
        self.dirty_portals = false;
        self.bootstrap_saved_worlds();
        self.sync_listeners();
    }

    fn bootstrap_saved_worlds(&mut self) {
        let loaded: Vec<WorldInfo> = world::list_worlds();
        let configs: Vec<WorldConfig> = self.worlds.values().cloned().collect();
        for cfg in configs {
            let already_loaded = loaded.iter().any(|w| w.id == cfg.id || w.name == cfg.id);
            let active_id = if already_loaded {
                loaded
                    .iter()
                    .find(|w| w.id == cfg.id || w.name == cfg.id)
                    .map(|w| w.id.clone())
                    .unwrap_or_else(|| cfg.id.clone())
            } else if cfg.auto_load && !is_vanilla_world(&cfg.id) {
                let created = if let Some(ref bundle) = cfg.bundle {
                    world::create_level_from_bundle(
                        &cfg.id,
                        bundle,
                        cfg.environment.dimension_type(),
                    )
                } else if cfg.void_gen || cfg.environment.is_void() {
                    world::create_void_level(&cfg.id, cfg.environment.dimension_type())
                } else {
                    world::create_level_typed(&cfg.id, cfg.environment.dimension_type(), false)
                };
                match created {
                    Some(id) => id,
                    None => {
                        log::log(
                            log::Level::Warn,
                            &format!("worlds: failed to auto-load level '{}'", cfg.id),
                        );
                        continue;
                    }
                }
            } else {
                continue;
            };

            apply_world_config(&active_id, &cfg);
        }
    }

    fn save_worlds(&mut self) {
        match serialize_worlds(&self.worlds) {
            Ok(yaml) => {
                if let Err(e) = storage::write_file(WORLDS_FILE, yaml.as_bytes()) {
                    log::log(log::Level::Error, &format!("worlds: save worlds.yml failed: {e}"));
                } else {
                    self.dirty_worlds = false;
                }
            }
            Err(e) => log::log(log::Level::Error, &format!("worlds: {e}")),
        }
    }

    fn save_portals(&mut self) {
        match serialize_portals(&self.portals) {
            Ok(yaml) => {
                if let Err(e) = storage::write_file(PORTALS_FILE, yaml.as_bytes()) {
                    log::log(log::Level::Error, &format!("worlds: save portals.yml failed: {e}"));
                } else {
                    self.dirty_portals = false;
                }
            }
            Err(e) => log::log(log::Level::Error, &format!("worlds: {e}")),
        }
    }

    /// Dynamically mute high-frequency listeners whenever unused.
    fn sync_listeners(&self) {
        events::set_listening(EventKind::PlayerMove, !self.portals.is_empty());
        let any_pvp_off = self.worlds.values().any(|w| !w.pvp);
        events::set_listening(EventKind::EntityDamage, any_pvp_off);
        let any_mob_filter = self
            .worlds
            .values()
            .any(|w| !w.allow_animals || !w.allow_monsters);
        events::set_listening(EventKind::CreatureSpawn, any_mob_filter);
    }

    fn resolve_loaded_world(&self, query: &str) -> Option<WorldInfo> {
        let q = query.trim().to_ascii_lowercase();
        let list = world::list_worlds();
        if let Some(w) = list.iter().find(|w| {
            w.id.eq_ignore_ascii_case(&q)
                || w.name.eq_ignore_ascii_case(&q)
                || w.id
                    .strip_prefix("minecraft:")
                    .is_some_and(|s| s.eq_ignore_ascii_case(&q))
        }) {
            return Some(w.clone());
        }
        // Check configured aliases.
        for cfg in self.worlds.values() {
            if cfg
                .alias
                .as_deref()
                .is_some_and(|a| a.eq_ignore_ascii_case(&q))
            {
                if let Some(w) = list.iter().find(|w| w.id == cfg.id || w.name == cfg.id) {
                    return Some(w.clone());
                }
            }
        }
        None
    }

    fn world_of(&mut self, player_id: &str) -> Option<String> {
        if let Some(w) = self.player_worlds.get(player_id) {
            return Some(w.clone());
        }
        if let Some(w) = player::world_of(player_id) {
            self.player_worlds.insert(player_id.to_string(), w.clone());
            return Some(w);
        }
        None
    }

    fn ensure_config_mut(&mut self, world_id: &str) -> &mut WorldConfig {
        self.worlds
            .entry(world_id.to_string())
            .or_insert_with(|| WorldConfig::new(world_id.to_string(), WorldEnvironment::Normal, false))
    }
}

static RUNTIME: LazyLock<Mutex<Option<Runtime>>> = LazyLock::new(|| Mutex::new(None));

struct WorldsPlugin;

fn is_vanilla_world(id: &str) -> bool {
    matches!(
        id,
        "minecraft:overworld" | "minecraft:the_nether" | "minecraft:the_end" | "world" | "world_nether" | "world_the_end"
    )
}

fn to_wit_difficulty(d: WorldDifficulty) -> Difficulty {
    match d {
        WorldDifficulty::Peaceful => Difficulty::Peaceful,
        WorldDifficulty::Easy => Difficulty::Easy,
        WorldDifficulty::Normal => Difficulty::Normal,
        WorldDifficulty::Hard => Difficulty::Hard,
    }
}

fn to_wit_gamemode(g: WorldGameMode) -> GameMode {
    match g {
        WorldGameMode::Survival => GameMode::Survival,
        WorldGameMode::Creative => GameMode::Creative,
        WorldGameMode::Adventure => GameMode::Adventure,
        WorldGameMode::Spectator => GameMode::Spectator,
    }
}

fn apply_world_config(world_id: &str, cfg: &WorldConfig) {
    if let Some(diff) = cfg.difficulty {
        world::set_difficulty(world_id, to_wit_difficulty(diff));
    }
    if cfg.weather.is_some() || cfg.time.is_some() {
        let (storm, thunder) = match cfg.weather {
            Some(WeatherMode::Rain) => (true, false),
            Some(WeatherMode::Thunder) => (true, true),
            _ => (false, false),
        };
        world::set_time_and_weather(world_id, cfg.time, storm, thunder);
    }
    if let Some(ref sp) = cfg.spawn {
        world::set_spawn_location(
            world_id,
            BlockPos {
                x: sp.x.floor() as i32,
                y: sp.y.floor() as i32,
                z: sp.z.floor() as i32,
            },
        );
    }
    for (rule, val) in &cfg.gamerules {
        world::set_game_rule(world_id, rule, val);
    }
}

fn teleport_to_world_spawn(rt: &Runtime, player_id: &str, world_id: &str) -> bool {
    let loc = if let Some(sp) = rt.worlds.get(world_id).and_then(|c| c.spawn.as_ref()) {
        Location {
            world: world_id.to_string(),
            pos: Vec3 {
                x: sp.x,
                y: sp.y,
                z: sp.z,
            },
            yaw: sp.yaw,
            pitch: sp.pitch,
        }
    } else if let Some(bp) = world::spawn_location(world_id) {
        Location {
            world: world_id.to_string(),
            pos: Vec3 {
                x: bp.x as f64 + 0.5,
                y: bp.y as f64,
                z: bp.z as f64 + 0.5,
            },
            yaw: 0.0,
            pitch: 0.0,
        }
    } else {
        let safe = world::safe_spawn(world_id, 0, 0);
        Location {
            world: world_id.to_string(),
            pos: safe,
            yaw: 0.0,
            pitch: 0.0,
        }
    };
    player::teleport_in(player_id, &loc)
}

fn send_mm(target: ChatTarget, mm: &str) {
    server::send_chat(&target, &minimessage_to_json(mm));
}

fn reply_mm(sender: &CommandSender, mm: &str) {
    match sender.kind {
        SenderKind::Console => send_mm(ChatTarget::Console, mm),
        SenderKind::Player => {
            if let Some(ref pid) = sender.player {
                send_mm(ChatTarget::Player(pid.clone()), mm);
            }
        }
    }
}

fn has_perm_player(player_id: &str, node: &str) -> bool {
    player::has_permission(player_id, node)
        || player::has_permission(player_id, "multiverse.*")
        || player::has_permission(player_id, "worlds.*")
}

fn has_perm_sender(sender: &CommandSender, node: &str) -> bool {
    match sender.kind {
        SenderKind::Console => true,
        SenderKind::Player => sender
            .player
            .as_deref()
            .is_some_and(|p| has_perm_player(p, node)),
    }
}

fn require_player(sender: &CommandSender) -> Option<String> {
    if sender.kind != SenderKind::Player {
        reply_mm(sender, &format!("{PREFIX}<red>This command must be run by a player.</red>"));
        return None;
    }
    sender.player.clone()
}

fn enforce_gamemode(rt: &Runtime, player_id: &str, world_id: &str) {
    if player::has_permission(player_id, "worlds.gamemode.bypass") {
        return;
    }
    if let Some(gm) = rt.worlds.get(world_id).and_then(|c| c.gamemode) {
        player::set_game_mode(player_id, to_wit_gamemode(gm));
    }
}

fn is_portal_wand(stack: &[u8]) -> bool {
    !stack.is_empty() && inventory::get_item_pdc(stack, WAND_PDC_KEY).as_deref() == Some("1")
}

impl Guest for WorldsPlugin {
    fn on_enable() {
        let mut rt = Runtime::new();

        events::register(EventKind::PlayerJoin, Priority::Monitor, false);
        events::register(EventKind::PlayerQuit, Priority::Monitor, false);
        events::register(EventKind::DimensionChange, Priority::Monitor, false);
        events::register(EventKind::PlayerMove, Priority::Low, true);
        events::register(EventKind::PlayerInteract, Priority::Low, true);
        events::register(EventKind::EntityDamage, Priority::Low, true);
        events::register(EventKind::CreatureSpawn, Priority::Low, true);
        events::register(EventKind::WorldLoad, Priority::Monitor, false);

        rt.load_from_storage();
        *RUNTIME.lock() = Some(rt);
        log::log(log::Level::Info, "beichen-worlds enabled.");
    }

    fn on_disable() {
        let mut guard = RUNTIME.lock();
        if let Some(rt) = guard.as_mut() {
            for task_id in rt.pending_gamemode_checks.keys().copied().collect::<Vec<_>>() {
                scheduler::cancel_task(task_id);
            }
            rt.pending_gamemode_checks.clear();
            if rt.dirty_worlds {
                rt.save_worlds();
            }
            if rt.dirty_portals {
                rt.save_portals();
            }
        }
        *guard = None;
    }

    fn on_event(_handler: u32, mut event: Event) -> Event {
        let mut guard = RUNTIME.lock();
        let Some(rt) = guard.as_mut() else {
            return event;
        };

        match &mut event {
            Event::PlayerJoin(ev) => {
                if let Some(w) = player::world_of(&ev.player) {
                    rt.player_worlds.insert(ev.player.clone(), w.clone());
                    if rt.worlds.get(&w).and_then(|c| c.gamemode).is_some()
                        && !player::has_permission(&ev.player, "worlds.gamemode.bypass")
                    {
                        let task_id = scheduler::run_task_later(JOIN_GAMEMODE_RETRY_TICKS);
                        rt.pending_gamemode_checks
                            .insert(task_id, (ev.player.clone(), w));
                    }
                }
            }
            Event::PlayerQuit(ev) => {
                rt.player_worlds.remove(&ev.player);
                rt.last_block.remove(&ev.player);
                rt.portal_cooldowns.remove(&ev.player);
                rt.selections.remove(&ev.player);
                rt.pending_gamemode_checks
                    .retain(|_, (uid, _)| uid != &ev.player);
            }
            Event::DimensionChange(ev) => {
                rt.player_worlds.insert(ev.player.clone(), ev.to.clone());
                rt.last_block.remove(&ev.player);
                enforce_gamemode(rt, &ev.player, &ev.to);
            }
            Event::WorldLoad(ev) => {
                if let Some(cfg) = rt.worlds.get(&ev.world).cloned() {
                    apply_world_config(&ev.world, &cfg);
                }
            }
            Event::PlayerInteract(ev) => {
                let held_wand = ev.item.as_deref().is_some_and(is_portal_wand);
                if held_wand
                    && has_perm_player(&ev.player, "multiverse.portal.create")
                    && let Some(pos) = ev.pos
                {
                    if let Some(w) = rt.world_of(&ev.player) {
                        let coord = BlockPos3::new(pos.x, pos.y, pos.z);
                        let sel = rt.selections.entry(ev.player.clone()).or_default();
                        if sel.world.as_deref() != Some(w.as_str()) {
                            sel.world = Some(w);
                            sel.pos1 = None;
                            sel.pos2 = None;
                        }
                        match ev.action {
                            InteractAction::LeftClickBlock => {
                                sel.pos1 = Some(coord);
                                ev.cancelled = true;
                                send_mm(
                                    ChatTarget::Player(ev.player.clone()),
                                    &format!(
                                        "{PREFIX}<green>Portal pos1 set to</green> <white>({}, {}, {})</white>",
                                        coord.x, coord.y, coord.z
                                    ),
                                );
                            }
                            InteractAction::RightClickBlock => {
                                sel.pos2 = Some(coord);
                                ev.cancelled = true;
                                send_mm(
                                    ChatTarget::Player(ev.player.clone()),
                                    &format!(
                                        "{PREFIX}<green>Portal pos2 set to</green> <white>({}, {}, {})</white>",
                                        coord.x, coord.y, coord.z
                                    ),
                                );
                            }
                            _ => {}
                        }
                    }
                }
            }
            Event::PlayerMove(ev) => {
                let Some(w) = rt.world_of(&ev.player) else {
                    return event;
                };
                let to_b = BlockPos3::new(
                    ev.to.x.floor() as i32,
                    ev.to.y.floor() as i32,
                    ev.to.z.floor() as i32,
                );
                if let Some((prev_w, prev_b)) = rt.last_block.get(&ev.player) {
                    if *prev_w == w && *prev_b == to_b {
                        return event;
                    }
                }
                rt.last_block.insert(ev.player.clone(), (w.clone(), to_b));

                let Some(portal) = rt.portals.portal_at(&w, to_b.x, to_b.y, to_b.z).cloned() else {
                    return event;
                };

                let now = clock::now_millis();
                if let Some(&until) = rt.portal_cooldowns.get(&ev.player) {
                    if now < until {
                        return event;
                    }
                }

                if let Some(ref perm) = portal.permission {
                    if !has_perm_player(&ev.player, perm) {
                        send_mm(
                            ChatTarget::Player(ev.player.clone()),
                            &format!("{PREFIX}<red>You don't have permission to use this portal.</red>"),
                        );
                        rt.portal_cooldowns
                            .insert(ev.player.clone(), now + portal.cooldown_ms as i64);
                        return event;
                    }
                }

                rt.portal_cooldowns
                    .insert(ev.player.clone(), now + portal.cooldown_ms as i64);

                match &portal.destination {
                    PortalDestination::WorldSpawn { world: target_q } => {
                        if let Some(info) = rt.resolve_loaded_world(target_q) {
                            teleport_to_world_spawn(rt, &ev.player, &info.id);
                        } else {
                            send_mm(
                                ChatTarget::Player(ev.player.clone()),
                                &format!("{PREFIX}<red>Destination world '{}' is not loaded.</red>", escape_mm(target_q)),
                            );
                        }
                    }
                    PortalDestination::Exact {
                        world: target_q,
                        x,
                        y,
                        z,
                        yaw,
                        pitch,
                    } => {
                        let target_id = rt
                            .resolve_loaded_world(target_q)
                            .map(|w| w.id)
                            .unwrap_or_else(|| target_q.clone());
                        player::teleport_in(
                            &ev.player,
                            &Location {
                                world: target_id,
                                pos: Vec3 {
                                    x: *x,
                                    y: *y,
                                    z: *z,
                                },
                                yaw: *yaw,
                                pitch: *pitch,
                            },
                        );
                    }
                }
            }
            Event::EntityDamage(ev) => {
                if let (EntityRef::Player(victim), Some(EntityRef::Player(_))) =
                    (&ev.victim, &ev.damager)
                {
                    if let Some(w) = rt.world_of(victim) {
                        if rt.worlds.get(&w).is_some_and(|c| !c.pvp) {
                            ev.cancelled = true;
                        }
                    }
                }
            }
            Event::CreatureSpawn(ev) => {
                if let Some(cfg) = rt.worlds.get(&ev.world) {
                    if !cfg.allow_animals && is_animal_mob(&ev.entity_type) {
                        ev.cancelled = true;
                    } else if !cfg.allow_monsters && is_monster_mob(&ev.entity_type) {
                        ev.cancelled = true;
                    }
                }
            }
            _ => {}
        }

        event
    }

    fn on_command(sender: CommandSender, label: String, args: Vec<String>) -> bool {
        let norm = label.to_ascii_lowercase();
        match norm.as_str() {
            "mv" | "worlds" => {
                if args
                    .first()
                    .is_some_and(|s| s.eq_ignore_ascii_case("portal") || s.eq_ignore_ascii_case("p"))
                {
                    handle_portal_command(&sender, &args[1..]);
                } else {
                    handle_world_command(&sender, &args);
                }
                true
            }
            "mvp" => {
                handle_portal_command(&sender, &args);
                true
            }
            _ => false,
        }
    }

    fn on_tab_complete(sender: CommandSender, label: String, args: Vec<String>) -> Vec<String> {
        let norm = label.to_ascii_lowercase();
        let cur = args.last().map(|s| s.to_ascii_lowercase()).unwrap_or_default();

        if norm == "mvp"
            || (matches!(norm.as_str(), "mv" | "worlds")
                && args.first().is_some_and(|s| s.eq_ignore_ascii_case("portal")))
        {
            let offset = if norm == "mvp" { 0 } else { 1 };
            let sub_args = &args[offset..];
            if sub_args.len() <= 1 {
                return ["wand", "pos1", "pos2", "create", "remove", "list", "info", "modify"]
                    .into_iter()
                    .filter(|s| s.starts_with(&cur))
                    .map(str::to_string)
                    .collect();
            }
            let guard = RUNTIME.lock();
            if let Some(rt) = guard.as_ref() {
                if sub_args.len() == 2
                    && matches!(sub_args[0].to_ascii_lowercase().as_str(), "remove" | "info" | "modify")
                {
                    return rt
                        .portals
                        .portals()
                        .keys()
                        .filter(|k| k.starts_with(&cur))
                        .cloned()
                        .collect();
                }
            }
            return Vec::new();
        }

        if !matches!(norm.as_str(), "mv" | "worlds") {
            return Vec::new();
        }

        if args.len() <= 1 {
            let subs = [
                ("list", "multiverse.core.list.worlds"),
                ("info", "multiverse.core.info"),
                ("tp", "multiverse.teleport.self.*"),
                ("create", "multiverse.core.create"),
                ("import", "multiverse.core.import"),
                ("unload", "multiverse.core.unload"),
                ("setspawn", "multiverse.core.spawn.set"),
                ("spawn", "multiverse.core.spawn.self"),
                ("modify", "multiverse.core.modify"),
                ("gamerule", "multiverse.core.gamerule"),
                ("portal", "multiverse.portal.list"),
                ("reload", "multiverse.core.reload"),
                ("help", "multiverse.core.list.worlds"),
            ];
            return subs
                .into_iter()
                .filter(|(s, p)| s.starts_with(&cur) && has_perm_sender(&sender, p))
                .map(|(s, _)| s.to_string())
                .collect();
        }

        let sub = args[0].to_ascii_lowercase();
        if args.len() == 2 && matches!(sub.as_str(), "info" | "tp" | "unload" | "spawn") {
            return world::list_worlds()
                .into_iter()
                .map(|w| w.id)
                .filter(|id| id.to_ascii_lowercase().starts_with(&cur))
                .collect();
        }
        if sub == "modify" && args.len() == 2 {
            return [
                "difficulty",
                "gamemode",
                "pvp",
                "animals",
                "monsters",
                "weather",
                "time",
                "keep-spawn",
                "respawn-world",
                "alias",
            ]
            .into_iter()
            .filter(|p| p.starts_with(&cur))
            .map(str::to_string)
            .collect();
        }
        if sub == "create" && args.len() == 3 {
            return ["normal", "nether", "end", "void"]
                .into_iter()
                .filter(|e| e.starts_with(&cur))
                .map(str::to_string)
                .collect();
        }

        Vec::new()
    }

    fn on_task(task: u32) {
        let mut guard = RUNTIME.lock();
        let Some(rt) = guard.as_mut() else {
            return;
        };
        let Some((player_id, world_id)) = rt.pending_gamemode_checks.remove(&task) else {
            return;
        };
        if rt.player_worlds.get(&player_id).map(String::as_str) == Some(world_id.as_str()) {
            enforce_gamemode(rt, &player_id, &world_id);
        }
    }
}

fn handle_world_command(sender: &CommandSender, args: &[String]) {
    if args.is_empty() || args[0].eq_ignore_ascii_case("help") {
        for line in format_help() {
            reply_mm(sender, &line);
        }
        return;
    }

    let mut guard = RUNTIME.lock();
    let Some(rt) = guard.as_mut() else {
        return;
    };

    let sub = args[0].to_ascii_lowercase();
    match sub.as_str() {
        "list" => {
            if !has_perm_sender(sender, "multiverse.core.list.worlds") {
                reply_mm(sender, &format!("{PREFIX}<red>No permission.</red>"));
                return;
            }
            let list = world::list_worlds();
            reply_mm(
                sender,
                &format!("{PREFIX}<aqua>Loaded worlds ({}):</aqua>", list.len()),
            );
            for w in list {
                let alias = rt
                    .worlds
                    .get(&w.id)
                    .and_then(|c| c.alias.as_deref())
                    .map(|a| format!(" <gray>[{}]</gray>", escape_mm(a)))
                    .unwrap_or_default();
                reply_mm(
                    sender,
                    &format!(
                        " <gray>-</gray> <white>{}</white>{alias} <dark_gray>({})</dark_gray>",
                        escape_mm(&w.id),
                        escape_mm(&w.dimension_type)
                    ),
                );
            }
        }
        "info" => {
            if !has_perm_sender(sender, "multiverse.core.info") {
                reply_mm(sender, &format!("{PREFIX}<red>No permission.</red>"));
                return;
            }
            let query = args
                .get(1)
                .cloned()
                .or_else(|| sender.player.as_deref().and_then(player::world_of))
                .unwrap_or_else(|| "minecraft:overworld".to_string());
            let Some(info) = rt.resolve_loaded_world(&query) else {
                reply_mm(sender, &format!("{PREFIX}<red>World '{}' not found.</red>", escape_mm(&query)));
                return;
            };
            let cfg = rt.worlds.get(&info.id);
            for line in format_world_info(&info.id, &info.dimension_type, cfg) {
                reply_mm(sender, &line);
            }
        }
        "tp" | "teleport" => {
            let Some(world_q) = args.get(1) else {
                reply_mm(sender, &format!("{PREFIX}<red>Usage: /mv tp <world> [player]</red>"));
                return;
            };
            let target_pid = if let Some(target_name) = args.get(2) {
                if !has_perm_sender(sender, "multiverse.teleport.other.*") {
                    reply_mm(sender, &format!("{PREFIX}<red>No permission to teleport others.</red>"));
                    return;
                }
                match server::get_player_info(target_name) {
                    Some(info) => info.uuid,
                    None => {
                        reply_mm(sender, &format!("{PREFIX}<red>Player '{}' is not online.</red>", escape_mm(target_name)));
                        return;
                    }
                }
            } else {
                if !has_perm_sender(sender, "multiverse.teleport.self.*") {
                    reply_mm(sender, &format!("{PREFIX}<red>No permission.</red>"));
                    return;
                }
                let Some(pid) = require_player(sender) else { return };
                pid
            };
            let Some(info) = rt.resolve_loaded_world(world_q) else {
                reply_mm(sender, &format!("{PREFIX}<red>World '{}' is not loaded.</red>", escape_mm(world_q)));
                return;
            };
            if teleport_to_world_spawn(rt, &target_pid, &info.id) {
                reply_mm(sender, &format!("{PREFIX}<green>Teleported to <white>{}</white>.</green>", escape_mm(&info.id)));
            } else {
                reply_mm(sender, &format!("{PREFIX}<red>Teleport failed.</red>"));
            }
        }
        "create" => {
            if !has_perm_sender(sender, "multiverse.core.create") {
                reply_mm(sender, &format!("{PREFIX}<red>No permission.</red>"));
                return;
            }
            let Some(raw_name) = args.get(1) else {
                reply_mm(sender, &format!("{PREFIX}<red>Usage: /mv create <name> [normal|nether|end|void] [void]</red>"));
                return;
            };
            let key = match normalize_world_key(raw_name) {
                Ok(k) => k,
                Err(e) => {
                    reply_mm(sender, &format!("{PREFIX}<red>{}</red>", escape_mm(&e)));
                    return;
                }
            };
            let env = args
                .get(2)
                .and_then(|s| WorldEnvironment::parse(s))
                .unwrap_or(WorldEnvironment::Normal);
            let void_flag = env.is_void()
                || args
                    .get(3)
                    .is_some_and(|s| s.eq_ignore_ascii_case("void") || s.eq_ignore_ascii_case("true"));

            let created = if void_flag {
                world::create_void_level(&key, env.dimension_type())
            } else {
                world::create_level_typed(&key, env.dimension_type(), false)
            };

            match created {
                Some(world_id) => {
                    let cfg = WorldConfig::new(world_id.clone(), env, void_flag);
                    rt.worlds.insert(world_id.clone(), cfg);
                    rt.dirty_worlds = true;
                    rt.save_worlds();
                    reply_mm(
                        sender,
                        &format!(
                            "{PREFIX}<green>Created world <white>{}</white> ({env:?}, void={void_flag}).</green>",
                            escape_mm(&world_id)
                        ),
                    );
                }
                None => reply_mm(sender, &format!("{PREFIX}<red>Failed to create world '{}'.</red>", escape_mm(&key))),
            }
        }
        "import" => {
            if !has_perm_sender(sender, "multiverse.core.import") {
                reply_mm(sender, &format!("{PREFIX}<red>No permission.</red>"));
                return;
            }
            let Some(raw_name) = args.get(1) else {
                reply_mm(sender, &format!("{PREFIX}<red>Usage: /mv import <name> [normal|nether|end|void] [bundle.zip]</red>"));
                return;
            };
            let key = match normalize_world_key(raw_name) {
                Ok(k) => k,
                Err(e) => {
                    reply_mm(sender, &format!("{PREFIX}<red>{}</red>", escape_mm(&e)));
                    return;
                }
            };
            let env = args
                .get(2)
                .and_then(|s| WorldEnvironment::parse(s))
                .unwrap_or(WorldEnvironment::Normal);
            let bundle = args.get(3).cloned();

            let loaded = if let Some(ref b) = bundle {
                world::create_level_from_bundle(&key, b, env.dimension_type())
            } else {
                world::create_level_typed(&key, env.dimension_type(), env.is_void())
            };

            match loaded {
                Some(world_id) => {
                    let mut cfg = WorldConfig::new(world_id.clone(), env, env.is_void());
                    cfg.bundle = bundle;
                    rt.worlds.insert(world_id.clone(), cfg);
                    rt.dirty_worlds = true;
                    rt.save_worlds();
                    reply_mm(sender, &format!("{PREFIX}<green>Imported world <white>{}</white>.</green>", escape_mm(&world_id)));
                }
                None => reply_mm(sender, &format!("{PREFIX}<red>Failed to import world '{}'.</red>", escape_mm(&key))),
            }
        }
        "unload" => {
            if !has_perm_sender(sender, "multiverse.core.unload") {
                reply_mm(sender, &format!("{PREFIX}<red>No permission.</red>"));
                return;
            }
            let Some(query) = args.get(1) else {
                reply_mm(sender, &format!("{PREFIX}<red>Usage: /mv unload <world></red>"));
                return;
            };
            let Some(info) = rt.resolve_loaded_world(query) else {
                reply_mm(sender, &format!("{PREFIX}<red>World '{}' is not loaded.</red>", escape_mm(query)));
                return;
            };
            if is_vanilla_world(&info.id) {
                reply_mm(sender, &format!("{PREFIX}<red>Vanilla dimensions cannot be unloaded.</red>"));
                return;
            }
            if world::unload_level(&info.id) {
                if let Some(cfg) = rt.worlds.get_mut(&info.id) {
                    cfg.auto_load = false;
                    rt.dirty_worlds = true;
                    rt.save_worlds();
                }
                reply_mm(sender, &format!("{PREFIX}<green>Unloaded world <white>{}</white>.</green>", escape_mm(&info.id)));
            } else {
                reply_mm(sender, &format!("{PREFIX}<red>Failed to unload '{}'.</red>", escape_mm(&info.id)));
            }
        }
        "setspawn" => {
            if !has_perm_sender(sender, "multiverse.core.spawn.set") {
                reply_mm(sender, &format!("{PREFIX}<red>No permission.</red>"));
                return;
            }
            let Some(pid) = require_player(sender) else { return };
            let Some(loc) = player::position(&pid) else { return };
            world::set_spawn_location(
                &loc.world,
                BlockPos {
                    x: loc.pos.x.floor() as i32,
                    y: loc.pos.y.floor() as i32,
                    z: loc.pos.z.floor() as i32,
                },
            );
            let cfg = rt.ensure_config_mut(&loc.world);
            cfg.spawn = Some(SpawnPoint {
                x: loc.pos.x,
                y: loc.pos.y,
                z: loc.pos.z,
                yaw: loc.yaw,
                pitch: loc.pitch,
            });
            rt.dirty_worlds = true;
            rt.save_worlds();
            reply_mm(
                sender,
                &format!(
                    "{PREFIX}<green>Spawn for <white>{}</white> set to ({:.1}, {:.1}, {:.1}).</green>",
                    escape_mm(&loc.world),
                    loc.pos.x,
                    loc.pos.y,
                    loc.pos.z
                ),
            );
        }
        "spawn" => {
            if !has_perm_sender(sender, "multiverse.core.spawn.self") {
                reply_mm(sender, &format!("{PREFIX}<red>No permission.</red>"));
                return;
            }
            let Some(pid) = require_player(sender) else { return };
            let target_id = if let Some(q) = args.get(1) {
                match rt.resolve_loaded_world(q) {
                    Some(info) => info.id,
                    None => {
                        reply_mm(sender, &format!("{PREFIX}<red>World '{}' not found.</red>", escape_mm(q)));
                        return;
                    }
                }
            } else {
                player::world_of(&pid).unwrap_or_else(|| "minecraft:overworld".to_string())
            };
            teleport_to_world_spawn(rt, &pid, &target_id);
            reply_mm(sender, &format!("{PREFIX}<green>Teleported to spawn of <white>{}</white>.</green>", escape_mm(&target_id)));
        }
        "modify" => {
            if !has_perm_sender(sender, "multiverse.core.modify") {
                reply_mm(sender, &format!("{PREFIX}<red>No permission.</red>"));
                return;
            }
            if args.len() < 3 {
                reply_mm(sender, &format!("{PREFIX}<red>Usage: /mv modify <prop> <val> [world]</red>"));
                return;
            }
            let prop = args[1].to_ascii_lowercase();
            let val = &args[2];
            let world_q = args
                .get(3)
                .cloned()
                .or_else(|| sender.player.as_deref().and_then(player::world_of))
                .unwrap_or_else(|| "minecraft:overworld".to_string());
            let Some(info) = rt.resolve_loaded_world(&world_q) else {
                reply_mm(sender, &format!("{PREFIX}<red>World '{}' not found.</red>", escape_mm(&world_q)));
                return;
            };

            let cfg = rt.ensure_config_mut(&info.id);
            let parse_bool = |s: &str| match s.to_ascii_lowercase().as_str() {
                "true" | "on" | "yes" | "allow" => Some(true),
                "false" | "off" | "no" | "deny" => Some(false),
                _ => None,
            };

            let result: Result<(), String> = match prop.as_str() {
                "difficulty" => match WorldDifficulty::parse(val) {
                    Some(d) => {
                        cfg.difficulty = Some(d);
                        world::set_difficulty(&info.id, to_wit_difficulty(d));
                        Ok(())
                    }
                    None => Err("Expected peaceful|easy|normal|hard.".to_string()),
                },
                "gamemode" | "gm" => {
                    if val.eq_ignore_ascii_case("none") {
                        cfg.gamemode = None;
                        Ok(())
                    } else if let Some(gm) = WorldGameMode::parse(val) {
                        cfg.gamemode = Some(gm);
                        Ok(())
                    } else {
                        Err("Expected survival|creative|adventure|spectator|none.".to_string())
                    }
                }
                "pvp" => match parse_bool(val) {
                    Some(b) => {
                        cfg.pvp = b;
                        Ok(())
                    }
                    None => Err("Expected true|false.".to_string()),
                },
                "animals" => match parse_bool(val) {
                    Some(b) => {
                        cfg.allow_animals = b;
                        Ok(())
                    }
                    None => Err("Expected true|false.".to_string()),
                },
                "monsters" => match parse_bool(val) {
                    Some(b) => {
                        cfg.allow_monsters = b;
                        Ok(())
                    }
                    None => Err("Expected true|false.".to_string()),
                },
                "weather" => match WeatherMode::parse(val) {
                    Some(wm) => {
                        cfg.weather = Some(wm);
                        let (storm, thunder) = match wm {
                            WeatherMode::Clear => (false, false),
                            WeatherMode::Rain => (true, false),
                            WeatherMode::Thunder => (true, true),
                        };
                        world::set_time_and_weather(&info.id, None, storm, thunder);
                        Ok(())
                    }
                    None => Err("Expected clear|rain|thunder.".to_string()),
                },
                "time" => match val.parse::<i64>() {
                    Ok(t) => {
                        cfg.time = Some(t);
                        world::set_time_and_weather(&info.id, Some(t), false, false);
                        Ok(())
                    }
                    Err(_) => Err("Expected integer tick time (e.g. 1000, 6000, 18000).".to_string()),
                },
                "keep-spawn" | "keepspawn" => match parse_bool(val) {
                    Some(b) => {
                        cfg.keep_spawn = b;
                        Ok(())
                    }
                    None => Err("Expected true|false.".to_string()),
                },
                "respawn-world" | "respawnworld" => {
                    cfg.respawn_world = if val.eq_ignore_ascii_case("none") {
                        None
                    } else {
                        Some(val.clone())
                    };
                    Ok(())
                }
                "alias" => {
                    cfg.alias = if val.eq_ignore_ascii_case("none") {
                        None
                    } else {
                        Some(val.clone())
                    };
                    Ok(())
                }
                _ => Err(format!("Unknown property '{prop}'.")),
            };

            match result {
                Ok(()) => {
                    rt.dirty_worlds = true;
                    rt.save_worlds();
                    rt.sync_listeners();
                    reply_mm(
                        sender,
                        &format!(
                            "{PREFIX}<green>Set <yellow>{prop}</yellow> on <white>{}</white> to <white>{}</white>.</green>",
                            escape_mm(&info.id),
                            escape_mm(val)
                        ),
                    );
                }
                Err(e) => reply_mm(sender, &format!("{PREFIX}<red>{}</red>", escape_mm(&e))),
            }
        }
        "gamerule" => {
            if !has_perm_sender(sender, "multiverse.core.gamerule") {
                reply_mm(sender, &format!("{PREFIX}<red>No permission.</red>"));
                return;
            }
            let Some(rule) = args.get(1) else {
                reply_mm(sender, &format!("{PREFIX}<red>Usage: /mv gamerule <rule> [value] [world]</red>"));
                return;
            };
            let world_q = args
                .get(3)
                .cloned()
                .or_else(|| sender.player.as_deref().and_then(player::world_of))
                .unwrap_or_else(|| "minecraft:overworld".to_string());
            let Some(info) = rt.resolve_loaded_world(&world_q) else {
                reply_mm(sender, &format!("{PREFIX}<red>World '{}' not found.</red>", escape_mm(&world_q)));
                return;
            };
            if let Some(val) = args.get(2) {
                world::set_game_rule(&info.id, rule, val);
                let cfg = rt.ensure_config_mut(&info.id);
                cfg.gamerules.insert(rule.clone(), val.clone());
                rt.dirty_worlds = true;
                rt.save_worlds();
                reply_mm(
                    sender,
                    &format!(
                        "{PREFIX}<green>Gamerule <yellow>{}</yellow> in <white>{}</white> set to <white>{}</white>.</green>",
                        escape_mm(rule),
                        escape_mm(&info.id),
                        escape_mm(val)
                    ),
                );
            } else {
                match world::get_game_rule(&info.id, rule) {
                    Some(v) => reply_mm(
                        sender,
                        &format!(
                            "{PREFIX}<aqua>{}</aqua> in <white>{}</white> = <white>{}</white>",
                            escape_mm(rule),
                            escape_mm(&info.id),
                            escape_mm(&v)
                        ),
                    ),
                    None => reply_mm(sender, &format!("{PREFIX}<red>Unknown gamerule '{}'.</red>", escape_mm(rule))),
                }
            }
        }
        "reload" => {
            if !has_perm_sender(sender, "multiverse.core.reload") {
                reply_mm(sender, &format!("{PREFIX}<red>No permission.</red>"));
                return;
            }
            rt.load_from_storage();
            reply_mm(sender, &format!("{PREFIX}<green>Reloaded worlds.yml and portals.yml.</green>"));
        }
        _ => {
            reply_mm(sender, &format!("{PREFIX}<red>Unknown subcommand. Use /mv help.</red>"));
        }
    }
}

fn handle_portal_command(sender: &CommandSender, args: &[String]) {
    if args.is_empty() {
        reply_mm(
            sender,
            &format!("{PREFIX}<aqua>Portal commands:</aqua> <yellow>/mvp wand|pos1|pos2|create|remove|list|info|modify</yellow>"),
        );
        return;
    }

    let mut guard = RUNTIME.lock();
    let Some(rt) = guard.as_mut() else {
        return;
    };

    let sub = args[0].to_ascii_lowercase();
    match sub.as_str() {
        "wand" => {
            if !has_perm_sender(sender, "multiverse.portal.create") {
                reply_mm(sender, &format!("{PREFIX}<red>No permission.</red>"));
                return;
            }
            let Some(pid) = require_player(sender) else { return };
            if let Some(stack) = inventory::make_item("minecraft:wooden_shovel", 1) {
                let stack = inventory::set_item_name(
                    &stack,
                    &minimessage_to_json("<aqua>Portal Selection Wand</aqua>"),
                );
                let stack = inventory::set_item_pdc(&stack, WAND_PDC_KEY, "1");
                inventory::add_item(&pid, &stack);
                reply_mm(sender, &format!("{PREFIX}<green>Portal wand added to your inventory.</green>"));
            }
        }
        "pos1" | "pos2" => {
            if !has_perm_sender(sender, "multiverse.portal.create") {
                reply_mm(sender, &format!("{PREFIX}<red>No permission.</red>"));
                return;
            }
            let Some(pid) = require_player(sender) else { return };
            let Some(loc) = player::position(&pid) else { return };
            let coord = BlockPos3::new(
                loc.pos.x.floor() as i32,
                loc.pos.y.floor() as i32,
                loc.pos.z.floor() as i32,
            );
            let sel = rt.selections.entry(pid).or_default();
            if sel.world.as_deref() != Some(loc.world.as_str()) {
                sel.world = Some(loc.world);
                sel.pos1 = None;
                sel.pos2 = None;
            }
            if sub == "pos1" {
                sel.pos1 = Some(coord);
                reply_mm(sender, &format!("{PREFIX}<green>Portal pos1 set to ({}, {}, {}).</green>", coord.x, coord.y, coord.z));
            } else {
                sel.pos2 = Some(coord);
                reply_mm(sender, &format!("{PREFIX}<green>Portal pos2 set to ({}, {}, {}).</green>", coord.x, coord.y, coord.z));
            }
        }
        "create" => {
            if !has_perm_sender(sender, "multiverse.portal.create") {
                reply_mm(sender, &format!("{PREFIX}<red>No permission.</red>"));
                return;
            }
            if args.len() < 3 {
                reply_mm(sender, &format!("{PREFIX}<red>Usage: /mvp create <name> <w:world|e:world:x,y,z></red>"));
                return;
            }
            let Some(pid) = require_player(sender) else { return };
            let Some(sel) = rt.selections.get(&pid) else {
                reply_mm(sender, &format!("{PREFIX}<red>Select portal bounds first with /mvp wand or /mvp pos1 & pos2.</red>"));
                return;
            };
            let (Some(w), Some(p1), Some(p2)) = (&sel.world, sel.pos1, sel.pos2) else {
                reply_mm(sender, &format!("{PREFIX}<red>Both pos1 and pos2 must be set.</red>"));
                return;
            };
            let dest = match PortalDestination::parse(&args[2]) {
                Ok(d) => d,
                Err(e) => {
                    reply_mm(sender, &format!("{PREFIX}<red>{}</red>", escape_mm(&e)));
                    return;
                }
            };
            let portal = Portal::new(args[1].clone(), w.clone(), p1, p2, dest);
            match rt.portals.add(portal) {
                Ok(()) => {
                    rt.dirty_portals = true;
                    rt.save_portals();
                    rt.sync_listeners();
                    reply_mm(sender, &format!("{PREFIX}<green>Portal <white>{}</white> created.</green>", escape_mm(&args[1])));
                }
                Err(e) => reply_mm(sender, &format!("{PREFIX}<red>{}</red>", escape_mm(&e))),
            }
        }
        "remove" | "delete" => {
            if !has_perm_sender(sender, "multiverse.portal.remove") {
                reply_mm(sender, &format!("{PREFIX}<red>No permission.</red>"));
                return;
            }
            let Some(name) = args.get(1) else {
                reply_mm(sender, &format!("{PREFIX}<red>Usage: /mvp remove <name></red>"));
                return;
            };
            if rt.portals.remove(name).is_some() {
                rt.dirty_portals = true;
                rt.save_portals();
                rt.sync_listeners();
                reply_mm(sender, &format!("{PREFIX}<green>Portal <white>{}</white> removed.</green>", escape_mm(name)));
            } else {
                reply_mm(sender, &format!("{PREFIX}<red>Portal '{}' not found.</red>", escape_mm(name)));
            }
        }
        "list" => {
            if !has_perm_sender(sender, "multiverse.portal.list") {
                reply_mm(sender, &format!("{PREFIX}<red>No permission.</red>"));
                return;
            }
            if rt.portals.is_empty() {
                reply_mm(sender, &format!("{PREFIX}<gray>No portals defined.</gray>"));
            } else {
                let names: Vec<String> = rt
                    .portals
                    .portals()
                    .values()
                    .map(|p| format!("<white>{}</white><gray>->{}</gray>", escape_mm(&p.name), escape_mm(&p.destination.describe())))
                    .collect();
                reply_mm(
                    sender,
                    &format!("{PREFIX}<aqua>Portals ({}):</aqua> {}", rt.portals.len(), names.join("<gray>, </gray>")),
                );
            }
        }
        "info" => {
            if !has_perm_sender(sender, "multiverse.portal.info") {
                reply_mm(sender, &format!("{PREFIX}<red>No permission.</red>"));
                return;
            }
            let Some(name) = args.get(1) else {
                reply_mm(sender, &format!("{PREFIX}<red>Usage: /mvp info <name></red>"));
                return;
            };
            if let Some(p) = rt.portals.get(name) {
                for line in format_portal_info(p) {
                    reply_mm(sender, &line);
                }
            } else {
                reply_mm(sender, &format!("{PREFIX}<red>Portal '{}' not found.</red>", escape_mm(name)));
            }
        }
        "modify" => {
            if !has_perm_sender(sender, "multiverse.portal.modify") {
                reply_mm(sender, &format!("{PREFIX}<red>No permission.</red>"));
                return;
            }
            if args.len() < 4 {
                reply_mm(sender, &format!("{PREFIX}<red>Usage: /mvp modify <name> <dest|permission|cooldown> <value></red>"));
                return;
            }
            let Some(p) = rt.portals.get_mut(&args[1]) else {
                reply_mm(sender, &format!("{PREFIX}<red>Portal '{}' not found.</red>", escape_mm(&args[1])));
                return;
            };
            match args[2].to_ascii_lowercase().as_str() {
                "dest" | "destination" => match PortalDestination::parse(&args[3]) {
                    Ok(d) => p.destination = d,
                    Err(e) => {
                        reply_mm(sender, &format!("{PREFIX}<red>{}</red>", escape_mm(&e)));
                        return;
                    }
                },
                "permission" | "perm" => {
                    p.permission = if args[3].eq_ignore_ascii_case("none") {
                        None
                    } else {
                        Some(args[3].clone())
                    };
                }
                "cooldown" => match args[3].parse::<u64>() {
                    Ok(ms) => p.cooldown_ms = ms,
                    Err(_) => {
                        reply_mm(sender, &format!("{PREFIX}<red>Cooldown must be milliseconds (unsigned integer).</red>"));
                        return;
                    }
                },
                _ => {
                    reply_mm(sender, &format!("{PREFIX}<red>Expected dest|permission|cooldown.</red>"));
                    return;
                }
            }
            rt.dirty_portals = true;
            rt.save_portals();
            reply_mm(sender, &format!("{PREFIX}<green>Updated portal <white>{}</white>.</green>", escape_mm(&args[1])));
        }
        _ => reply_mm(sender, &format!("{PREFIX}<red>Unknown portal subcommand.</red>")),
    }
}

bindings::export!(WorldsPlugin with_types_in bindings);
