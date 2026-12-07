use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};

#[inline]
pub fn chunk_of(x: i32, z: i32) -> (i32, i32) {
    (x.div_euclid(16), z.div_euclid(16))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlockPos3 {
    pub x: i32,
    pub y: i32,
    pub z: i32,
}

impl BlockPos3 {
    pub const fn new(x: i32, y: i32, z: i32) -> Self {
        Self { x, y, z }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PortalDestination {
    /// Teleport to target world's spawn (`w:<world>` or `spawn:<world>`).
    WorldSpawn { world: String },
    /// Teleport to explicit coordinates (`e:<world>:<x>,<y>,<z>[,yaw,pitch]`).
    Exact {
        world: String,
        x: f64,
        y: f64,
        z: f64,
        #[serde(default)]
        yaw: f32,
        #[serde(default)]
        pitch: f32,
    },
}

impl PortalDestination {
    /// Parse destination strings:
    /// - `w:<world>` or `spawn:<world>`
    /// - `e:<world>:<x>,<y>,<z>` or `e:<world>:<x>,<y>,<z>,<yaw>,<pitch>`
    /// - bare `<world>` (treated as `WorldSpawn`)
    pub fn parse(raw: &str) -> Result<Self, String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err("Portal destination cannot be empty.".to_string());
        }
        if let Some(w) = trimmed
            .strip_prefix("w:")
            .or_else(|| trimmed.strip_prefix("spawn:"))
        {
            let w = w.trim();
            if w.is_empty() {
                return Err("World name cannot be empty.".to_string());
            }
            return Ok(Self::WorldSpawn {
                world: w.to_string(),
            });
        }
        if let Some(rest) = trimmed.strip_prefix("e:") {
            // Format: <world>:<x>,<y>,<z>[,<yaw>,<pitch>]
            // Note: world id may contain `:` (e.g., `minecraft:overworld:0,64,0`), so split on last `:`.
            let Some((world, coords)) = rest.rsplit_once(':') else {
                return Err("Exact destination format: e:<world>:<x>,<y>,<z>[,yaw,pitch]".to_string());
            };
            let parts: Vec<&str> = coords.split(',').map(str::trim).collect();
            if parts.len() != 3 && parts.len() != 5 {
                return Err("Expected 3 (x,y,z) or 5 (x,y,z,yaw,pitch) coordinates.".to_string());
            }
            let x = parts[0].parse::<f64>().map_err(|_| "Invalid x coordinate.")?;
            let y = parts[1].parse::<f64>().map_err(|_| "Invalid y coordinate.")?;
            let z = parts[2].parse::<f64>().map_err(|_| "Invalid z coordinate.")?;
            let (yaw, pitch) = if parts.len() == 5 {
                (
                    parts[3].parse::<f32>().map_err(|_| "Invalid yaw.")?,
                    parts[4].parse::<f32>().map_err(|_| "Invalid pitch.")?,
                )
            } else {
                (0.0, 0.0)
            };
            return Ok(Self::Exact {
                world: world.trim().to_string(),
                x,
                y,
                z,
                yaw,
                pitch,
            });
        }

        Ok(Self::WorldSpawn {
            world: trimmed.to_string(),
        })
    }

    pub fn describe(&self) -> String {
        match self {
            Self::WorldSpawn { world } => format!("w:{world}"),
            Self::Exact {
                world,
                x,
                y,
                z,
                yaw,
                pitch,
            } => format!("e:{world}:{x:.1},{y:.1},{z:.1},{yaw:.0},{pitch:.0}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Portal {
    pub name: String,
    pub world: String,
    pub min_x: i32,
    pub min_y: i32,
    pub min_z: i32,
    pub max_x: i32,
    pub max_y: i32,
    pub max_z: i32,
    pub destination: PortalDestination,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission: Option<String>,
    #[serde(default = "default_cooldown_ms")]
    pub cooldown_ms: u64,
}

fn default_cooldown_ms() -> u64 {
    2000
}

impl Portal {
    pub fn new(
        name: String,
        world: String,
        a: BlockPos3,
        b: BlockPos3,
        destination: PortalDestination,
    ) -> Self {
        Self {
            name,
            world,
            min_x: a.x.min(b.x),
            min_y: a.y.min(b.y),
            min_z: a.z.min(b.z),
            max_x: a.x.max(b.x),
            max_y: a.y.max(b.y),
            max_z: a.z.max(b.z),
            destination,
            permission: None,
            cooldown_ms: default_cooldown_ms(),
        }
    }

    pub fn contains(&self, x: i32, y: i32, z: i32) -> bool {
        x >= self.min_x
            && x <= self.max_x
            && y >= self.min_y
            && y <= self.max_y
            && z >= self.min_z
            && z <= self.max_z
    }
}

/// Chunk-indexed portal store so move queries are O(portals-in-chunk) and 0 overhead when empty.
#[derive(Debug, Default, Clone)]
pub struct PortalManager {
    portals: BTreeMap<String, Portal>,
    chunk_index: HashMap<(String, i32, i32), Vec<String>>,
}

impl PortalManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_map(portals: BTreeMap<String, Portal>) -> Self {
        let mut mgr = Self {
            portals,
            chunk_index: HashMap::new(),
        };
        mgr.rebuild_index();
        mgr
    }

    pub fn is_empty(&self) -> bool {
        self.portals.is_empty()
    }

    pub fn len(&self) -> usize {
        self.portals.len()
    }

    pub fn portals(&self) -> &BTreeMap<String, Portal> {
        &self.portals
    }

    pub fn get(&self, name: &str) -> Option<&Portal> {
        self.portals.get(&name.trim().to_ascii_lowercase())
    }

    pub fn get_mut(&mut self, name: &str) -> Option<&mut Portal> {
        self.portals.get_mut(&name.trim().to_ascii_lowercase())
    }

    pub fn add(&mut self, mut portal: Portal) -> Result<(), String> {
        let norm = portal.name.trim().to_ascii_lowercase();
        if norm.is_empty() || norm.len() > 48 {
            return Err("Portal name must be 1..=48 characters.".to_string());
        }
        if !norm
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            return Err("Portal name may only contain letters, digits, '_' and '-'.".to_string());
        }
        if self.portals.contains_key(&norm) {
            return Err(format!("Portal '{norm}' already exists."));
        }
        portal.name = norm.clone();
        self.portals.insert(norm, portal);
        self.rebuild_index();
        Ok(())
    }

    pub fn remove(&mut self, name: &str) -> Option<Portal> {
        let removed = self.portals.remove(&name.trim().to_ascii_lowercase());
        if removed.is_some() {
            self.rebuild_index();
        }
        removed
    }

    /// O(portals-in-chunk) lookup for the first matching portal at `(world, x, y, z)`.
    pub fn portal_at(&self, world: &str, x: i32, y: i32, z: i32) -> Option<&Portal> {
        let (cx, cz) = chunk_of(x, z);
        let ids = self.chunk_index.get(&(world.to_string(), cx, cz))?;
        for id in ids {
            if let Some(p) = self.portals.get(id) {
                if p.contains(x, y, z) {
                    return Some(p);
                }
            }
        }
        None
    }

    pub fn rebuild_index(&mut self) {
        self.chunk_index.clear();
        for (name, p) in &self.portals {
            let (min_cx, min_cz) = chunk_of(p.min_x, p.min_z);
            let (max_cx, max_cz) = chunk_of(p.max_x, p.max_z);
            for cx in min_cx..=max_cx {
                for cz in min_cz..=max_cz {
                    self.chunk_index
                        .entry((p.world.clone(), cx, cz))
                        .or_default()
                        .push(name.clone());
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portal_destination_parsing() {
        let d1 = PortalDestination::parse("w:minecraft:the_nether").unwrap();
        assert_eq!(
            d1,
            PortalDestination::WorldSpawn {
                world: "minecraft:the_nether".to_string()
            }
        );

        let d2 = PortalDestination::parse("e:minecraft:overworld:10.5,64,-20.25,90,0").unwrap();
        assert_eq!(
            d2,
            PortalDestination::Exact {
                world: "minecraft:overworld".to_string(),
                x: 10.5,
                y: 64.0,
                z: -20.25,
                yaw: 90.0,
                pitch: 0.0,
            }
        );
    }

    #[test]
    fn portal_chunk_index_lookup() {
        let mut mgr = PortalManager::new();
        assert!(mgr.is_empty());
        let p = Portal::new(
            "hub_gate".to_string(),
            "minecraft:overworld".to_string(),
            BlockPos3::new(-2, 64, 14),
            BlockPos3::new(2, 68, 18),
            PortalDestination::WorldSpawn {
                world: "lobby".to_string(),
            },
        );
        mgr.add(p).unwrap();

        assert_eq!(mgr.len(), 1);
        assert!(mgr.portal_at("minecraft:overworld", 0, 65, 16).is_some());
        assert!(mgr.portal_at("minecraft:overworld", 0, 70, 16).is_none());
        assert!(mgr.portal_at("minecraft:the_nether", 0, 65, 16).is_none());

        mgr.remove("hub_gate").unwrap();
        assert!(mgr.is_empty());
        assert!(mgr.portal_at("minecraft:overworld", 0, 65, 16).is_none());
    }
}
