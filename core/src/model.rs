use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WorldEnvironment {
    Normal,
    Nether,
    End,
    Void,
}

impl WorldEnvironment {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "normal" | "overworld" | "minecraft:overworld" => Some(Self::Normal),
            "nether" | "the_nether" | "minecraft:the_nether" => Some(Self::Nether),
            "end" | "the_end" | "minecraft:the_end" => Some(Self::End),
            "void" | "empty" => Some(Self::Void),
            _ => None,
        }
    }

    pub fn dimension_type(self) -> &'static str {
        match self {
            Self::Normal | Self::Void => "minecraft:overworld",
            Self::Nether => "minecraft:the_nether",
            Self::End => "minecraft:the_end",
        }
    }

    pub fn is_void(self) -> bool {
        matches!(self, Self::Void)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WorldDifficulty {
    Peaceful,
    Easy,
    Normal,
    Hard,
}

impl WorldDifficulty {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "peaceful" | "0" => Some(Self::Peaceful),
            "easy" | "1" => Some(Self::Easy),
            "normal" | "2" => Some(Self::Normal),
            "hard" | "3" => Some(Self::Hard),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WorldGameMode {
    Survival,
    Creative,
    Adventure,
    Spectator,
}

impl WorldGameMode {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "survival" | "s" | "0" => Some(Self::Survival),
            "creative" | "c" | "1" => Some(Self::Creative),
            "adventure" | "a" | "2" => Some(Self::Adventure),
            "spectator" | "sp" | "3" => Some(Self::Spectator),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WeatherMode {
    Clear,
    Rain,
    Thunder,
}

impl WeatherMode {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "clear" | "sun" | "off" => Some(Self::Clear),
            "rain" | "storm" => Some(Self::Rain),
            "thunder" | "thundering" => Some(Self::Thunder),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SpawnPoint {
    pub x: f64,
    pub y: f64,
    pub z: f64,
    #[serde(default)]
    pub yaw: f32,
    #[serde(default)]
    pub pitch: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorldConfig {
    /// Runtime world ID (e.g. `minecraft:overworld` or custom key).
    pub id: String,
    #[serde(default = "default_env")]
    pub environment: WorldEnvironment,
    #[serde(default)]
    pub void_gen: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bundle: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alias: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub difficulty: Option<WorldDifficulty>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gamemode: Option<WorldGameMode>,
    #[serde(default = "default_true")]
    pub pvp: bool,
    #[serde(default = "default_true")]
    pub allow_animals: bool,
    #[serde(default = "default_true")]
    pub allow_monsters: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weather: Option<WeatherMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time: Option<i64>,
    #[serde(default = "default_true")]
    pub keep_spawn: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub respawn_world: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spawn: Option<SpawnPoint>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub gamerules: BTreeMap<String, String>,
    #[serde(default = "default_true")]
    pub auto_load: bool,
}

fn default_env() -> WorldEnvironment {
    WorldEnvironment::Normal
}

fn default_true() -> bool {
    true
}

impl WorldConfig {
    pub fn new(id: String, environment: WorldEnvironment, void_gen: bool) -> Self {
        Self {
            id,
            environment,
            void_gen,
            bundle: None,
            alias: None,
            difficulty: None,
            gamemode: None,
            pvp: true,
            allow_animals: true,
            allow_monsters: true,
            weather: None,
            time: None,
            keep_spawn: true,
            respawn_world: None,
            spawn: None,
            gamerules: BTreeMap::new(),
            auto_load: true,
        }
    }

    pub fn display_name(&self) -> &str {
        self.alias.as_deref().unwrap_or(&self.id)
    }
}

pub fn normalize_world_key(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim().to_ascii_lowercase();
    if trimmed.is_empty() || trimmed.len() > 64 {
        return Err("World key must be 1..=64 characters.".to_string());
    }
    if !trimmed
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b':')
    {
        return Err("World key may only contain letters, digits, '_', '-', and ':'.".to_string());
    }
    Ok(trimmed)
}

pub fn is_animal_mob(entity_type: &str) -> bool {
    let id = entity_type.strip_prefix("minecraft:").unwrap_or(entity_type);
    matches!(
        id,
        "cow"
            | "pig"
            | "sheep"
            | "chicken"
            | "horse"
            | "donkey"
            | "mule"
            | "rabbit"
            | "wolf"
            | "cat"
            | "ocelot"
            | "fox"
            | "bee"
            | "goat"
            | "llama"
            | "panda"
            | "parrot"
            | "polar_bear"
            | "turtle"
            | "dolphin"
            | "squid"
            | "glow_squid"
            | "cod"
            | "salmon"
            | "pufferfish"
            | "tropical_fish"
            | "axolotl"
            | "frog"
            | "tadpole"
            | "camel"
            | "sniffer"
            | "armadillo"
            | "mooshroom"
            | "strider"
            | "bat"
    )
}

pub fn is_monster_mob(entity_type: &str) -> bool {
    let id = entity_type.strip_prefix("minecraft:").unwrap_or(entity_type);
    matches!(
        id,
        "zombie"
            | "zombie_villager"
            | "husk"
            | "drowned"
            | "skeleton"
            | "stray"
            | "bogged"
            | "wither_skeleton"
            | "creeper"
            | "spider"
            | "cave_spider"
            | "enderman"
            | "witch"
            | "slime"
            | "magma_cube"
            | "blaze"
            | "ghast"
            | "hoglin"
            | "zoglin"
            | "piglin"
            | "piglin_brute"
            | "zombified_piglin"
            | "pillager"
            | "vindicator"
            | "evoker"
            | "ravager"
            | "vex"
            | "phantom"
            | "silverfish"
            | "endermite"
            | "guardian"
            | "elder_guardian"
            | "shulker"
            | "warden"
            | "breeze"
            | "creaking"
    )
}
