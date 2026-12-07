use crate::model::WorldConfig;
use crate::portal::Portal;

pub const PREFIX: &str = "<dark_gray>[<aqua>Worlds</aqua>]</dark_gray> ";

pub fn escape_mm(input: &str) -> String {
    input.replace('<', "\\<")
}

pub fn format_world_info(id: &str, dim_type: &str, cfg: Option<&WorldConfig>) -> Vec<String> {
    let mut lines = vec![format!(
        "{PREFIX}<aqua>World <white>{}</white></aqua> <gray>(dimension: {})</gray>",
        escape_mm(id),
        escape_mm(dim_type)
    )];
    if let Some(c) = cfg {
        if let Some(ref alias) = c.alias {
            lines.push(format!("<gray>Alias:</gray> <white>{}</white>", escape_mm(alias)));
        }
        lines.push(format!(
            "<gray>PvP:</gray> <white>{}</white> <gray>| Animals:</gray> <white>{}</white> <gray>| Monsters:</gray> <white>{}</white>",
            c.pvp, c.allow_animals, c.allow_monsters
        ));
        if let Some(gm) = c.gamemode {
            lines.push(format!("<gray>GameMode:</gray> <white>{gm:?}</white>"));
        }
        if let Some(diff) = c.difficulty {
            lines.push(format!("<gray>Difficulty:</gray> <white>{diff:?}</white>"));
        }
        if let Some(ref rw) = c.respawn_world {
            lines.push(format!("<gray>Respawn World:</gray> <white>{}</white>", escape_mm(rw)));
        }
    }
    lines
}

pub fn format_portal_info(p: &Portal) -> Vec<String> {
    vec![
        format!("{PREFIX}<aqua>Portal <white>{}</white></aqua>", escape_mm(&p.name)),
        format!(
            "<gray>Bounds:</gray> <white>{} ({}, {}, {}) -> ({}, {}, {})</white>",
            escape_mm(&p.world),
            p.min_x,
            p.min_y,
            p.min_z,
            p.max_x,
            p.max_y,
            p.max_z
        ),
        format!(
            "<gray>Destination:</gray> <white>{}</white>",
            escape_mm(&p.destination.describe())
        ),
        format!(
            "<gray>Permission:</gray> <white>{}</white> <gray>| Cooldown:</gray> <white>{}ms</white>",
            p.permission.as_deref().unwrap_or("(none)"),
            p.cooldown_ms
        ),
    ]
}

pub fn format_help() -> Vec<String> {
    vec![
        format!("{PREFIX}<aqua>Commands:</aqua>"),
        "<yellow>/mv list</yellow> <gray>- List loaded worlds</gray>".to_string(),
        "<yellow>/mv info [world]</yellow> <gray>- Inspect world settings</gray>".to_string(),
        "<yellow>/mv tp <world> [player]</yellow> <gray>- Teleport to a world</gray>".to_string(),
        "<yellow>/mv create <name> [normal|nether|end|void]</yellow> <gray>- Create a runtime world</gray>".to_string(),
        "<yellow>/mv import <name> [env] [bundle.zip]</yellow> <gray>- Load or unpack a world</gray>".to_string(),
        "<yellow>/mv unload <world></yellow> <gray>- Unload a custom runtime world</gray>".to_string(),
        "<yellow>/mv setspawn | spawn [world]</yellow> <gray>- Set or teleport to world spawn</gray>".to_string(),
        "<yellow>/mv modify <prop> <val> [world]</yellow> <gray>- Configure world properties</gray>".to_string(),
        "<yellow>/mv gamerule <rule> [value] [world]</yellow> <gray>- Get or set a gamerule</gray>".to_string(),
        "<yellow>/mvp <wand|pos1|pos2|create|remove|list|info|modify></yellow> <gray>- Manage portals</gray>".to_string(),
        "<yellow>/mv reload</yellow> <gray>- Reload worlds.yml and portals.yml</gray>".to_string(),
    ]
}
