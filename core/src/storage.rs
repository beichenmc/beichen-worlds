use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::model::WorldConfig;
use crate::portal::{Portal, PortalManager};

#[derive(Debug, Default, Serialize, Deserialize)]
struct WorldsDiskFile {
    #[serde(default)]
    worlds: BTreeMap<String, WorldConfig>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct PortalsDiskFile {
    #[serde(default)]
    portals: BTreeMap<String, Portal>,
}

pub fn serialize_worlds(worlds: &BTreeMap<String, WorldConfig>) -> Result<String, String> {
    let file = WorldsDiskFile {
        worlds: worlds.clone(),
    };
    serde_yaml::to_string(&file).map_err(|e| format!("Failed to serialize worlds.yml: {e}"))
}

pub fn deserialize_worlds(raw: &str) -> Result<BTreeMap<String, WorldConfig>, String> {
    if raw.trim().is_empty() {
        return Ok(BTreeMap::new());
    }
    let file: WorldsDiskFile =
        serde_yaml::from_str(raw).map_err(|e| format!("Invalid worlds.yml: {e}"))?;
    Ok(file.worlds)
}

pub fn serialize_portals(mgr: &PortalManager) -> Result<String, String> {
    let file = PortalsDiskFile {
        portals: mgr.portals().clone(),
    };
    serde_yaml::to_string(&file).map_err(|e| format!("Failed to serialize portals.yml: {e}"))
}

pub fn deserialize_portals(raw: &str) -> Result<PortalManager, String> {
    if raw.trim().is_empty() {
        return Ok(PortalManager::new());
    }
    let file: PortalsDiskFile =
        serde_yaml::from_str(raw).map_err(|e| format!("Invalid portals.yml: {e}"))?;
    Ok(PortalManager::from_map(file.portals))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{WorldDifficulty, WorldEnvironment, WorldGameMode};
    use crate::portal::{BlockPos3, PortalDestination};

    #[test]
    fn roundtrip_worlds_and_portals_yaml() {
        let mut worlds = BTreeMap::new();
        let mut cfg = WorldConfig::new("creative_plot".to_string(), WorldEnvironment::Void, true);
        cfg.difficulty = Some(WorldDifficulty::Peaceful);
        cfg.gamemode = Some(WorldGameMode::Creative);
        cfg.pvp = false;
        cfg.alias = Some("Plots".to_string());
        worlds.insert(cfg.id.clone(), cfg);

        let wyaml = serialize_worlds(&worlds).unwrap();
        let wloaded = deserialize_worlds(&wyaml).unwrap();
        let w = wloaded.get("creative_plot").unwrap();
        assert_eq!(w.gamemode, Some(WorldGameMode::Creative));
        assert!(!w.pvp);
        assert_eq!(w.alias.as_deref(), Some("Plots"));

        let mut pmgr = PortalManager::new();
        pmgr.add(Portal::new(
            "to_plots".to_string(),
            "minecraft:overworld".to_string(),
            BlockPos3::new(0, 64, 0),
            BlockPos3::new(3, 68, 0),
            PortalDestination::WorldSpawn {
                world: "creative_plot".to_string(),
            },
        ))
        .unwrap();

        let pyaml = serialize_portals(&pmgr).unwrap();
        let ploaded = deserialize_portals(&pyaml).unwrap();
        assert_eq!(ploaded.len(), 1);
        assert!(ploaded.portal_at("minecraft:overworld", 1, 65, 0).is_some());
    }
}
