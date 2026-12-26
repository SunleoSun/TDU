//! Road primitive evidence from the canonical sector render chain.

use crate::world::HawaiiSectorCell;
use crate::world_scene::{WorldModelSet, WorldModelSetError};
use std::error::Error;
use std::fmt;
use tdu_formats::geometry_3dg::NativeDrawRange;
use tdu_formats::material_2dm::{ROAD_DETAIL_TEXTURE_TYPE, ROAD_PARAMETER_HASH};

/// Geometric orientation bins, not a pavement classifier. Winding is retained.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct FaceEvidence {
    pub upward: u32,
    pub downward: u32,
    pub steep: u32,
    pub degenerate: u32,
    pub upward_area: f64,
    pub downward_area: f64,
    pub steep_area: f64,
}

impl FaceEvidence {
    fn add(&mut self, a: [f32; 3], b: [f32; 3], c: [f32; 3]) {
        let u = std::array::from_fn::<_, 3, _>(|i| f64::from(b[i]) - f64::from(a[i]));
        let v = std::array::from_fn::<_, 3, _>(|i| f64::from(c[i]) - f64::from(a[i]));
        let cross = [
            u[1] * v[2] - u[2] * v[1],
            u[2] * v[0] - u[0] * v[2],
            u[0] * v[1] - u[1] * v[0],
        ];
        let length = cross.iter().map(|x| x * x).sum::<f64>().sqrt();
        if length == 0.0 {
            self.degenerate += 1;
            return;
        }
        let y = cross[1] / length;
        let area = length * 0.5;
        if y >= 0.8 {
            self.upward += 1;
            self.upward_area += area;
        } else if y <= -0.8 {
            self.downward += 1;
            self.downward_area += area;
        } else {
            self.steep += 1;
            self.steep_area += area;
        }
    }
}

/// A first-visible-LOD road primitive, with absolute world bounds and raw native draw range.
#[derive(Debug, Clone, PartialEq)]
pub struct RoadPrimitiveEvidence {
    pub cell: HawaiiSectorCell,
    pub template_hash: u64,
    pub object_hash: u64,
    pub primitive_section_offset: u32,
    pub material_hash: u64,
    pub detail_hash: u64,
    pub shadow_hash: Option<u64>,
    pub custom_flags: [u8; 8],
    pub native_draw: NativeDrawRange,
    pub world_min: [f32; 3],
    pub world_max: [f32; 3],
    pub decoded_indices: u32,
    pub skipped_primitives_in_mesh: usize,
    pub faces: FaceEvidence,
}

#[derive(Debug)]
pub enum RoadEvidenceError {
    World(WorldModelSetError),
    InvalidPrimitiveRange,
}

impl fmt::Display for RoadEvidenceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::World(e) => write!(f, "{e}"),
            Self::InvalidPrimitiveRange => f.write_str("road primitive has invalid decoded range"),
        }
    }
}

impl Error for RoadEvidenceError {}

/// Inspect the existing visible-mesh fallback, not all retail LODs/passes or surface ownership.
pub fn sector_road_evidence(
    cell: HawaiiSectorCell,
    bank_bytes: &[u8],
) -> Result<Vec<RoadPrimitiveEvidence>, RoadEvidenceError> {
    let Some(models) = WorldModelSet::from_sector_bank(bank_bytes).map_err(RoadEvidenceError::World)? else {
        return Ok(Vec::new());
    };
    let meshes = models.scene_instance_meshes(cell).map_err(RoadEvidenceError::World)?;
    let mut evidence = Vec::new();
    for mesh in meshes {
        for primitive in mesh.primitives {
            let Some(material) = primitive.material else { continue };
            if material.parameter_hash != ROAD_PARAMETER_HASH
                || material.texture_type_hash != Some(ROAD_DETAIL_TEXTURE_TYPE)
            {
                continue;
            }
            let Some(detail_hash) = material.texture_hash else { continue };
            let start = primitive.index_start as usize;
            let end = start.checked_add(primitive.index_count as usize)
                .ok_or(RoadEvidenceError::InvalidPrimitiveRange)?;
            let indices = mesh.indices.get(start..end).ok_or(RoadEvidenceError::InvalidPrimitiveRange)?;
            if indices.is_empty() || indices.len() % 3 != 0 {
                return Err(RoadEvidenceError::InvalidPrimitiveRange);
            }
            let mut minimum = [f32::INFINITY; 3];
            let mut maximum = [f32::NEG_INFINITY; 3];
            let mut faces = FaceEvidence::default();
            for tri in indices.chunks_exact(3) {
                let a = *mesh.vertices.get(tri[0] as usize).ok_or(RoadEvidenceError::InvalidPrimitiveRange)?;
                let b = *mesh.vertices.get(tri[1] as usize).ok_or(RoadEvidenceError::InvalidPrimitiveRange)?;
                let c = *mesh.vertices.get(tri[2] as usize).ok_or(RoadEvidenceError::InvalidPrimitiveRange)?;
                for v in [a,b,c] {
                    for i in 0..3 {
                        minimum[i] = minimum[i].min(v[i]);
                        maximum[i] = maximum[i].max(v[i]);
                    }
                }
                faces.add(a,b,c);
            }
            evidence.push(RoadPrimitiveEvidence {
                cell, template_hash: mesh.template_hash, object_hash: mesh.object_hash,
                primitive_section_offset: primitive.primitive_section_offset,
                material_hash: material.material_hash, detail_hash,
                shadow_hash: material.road_shadow_hash, custom_flags: material.custom_flags,
                native_draw: primitive.native_draw,
                world_min: minimum, world_max: maximum, decoded_indices: primitive.index_count,
                skipped_primitives_in_mesh: mesh.skipped_primitives,
                faces,
            });
        }
    }
    Ok(evidence)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn geometric_orientation_bins_preserve_winding_and_area() {
        let mut evidence = FaceEvidence::default();
        let a = [0.0,0.0,0.0];
        let b = [0.0,0.0,2.0];
        let c = [3.0,0.0,0.0];
        evidence.add(a,b,c);
        evidence.add(a,c,b);
        evidence.add(a,[1.0,0.0,0.0],[0.0,1.0,0.0]);
        evidence.add(a,a,b);
        assert_eq!((evidence.upward,evidence.downward,evidence.steep,evidence.degenerate),(1,1,1,1));
        assert_eq!((evidence.upward_area,evidence.downward_area,evidence.steep_area),(3.0,3.0,0.5));
    }

    #[test]
    #[ignore = "requires local retail Test Drive Unlimited data"]
    fn adjacent_road_material_evidence_matches_two_real_sectors() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../game/Euro/Bnk/Level/Hawai");
        let mut found = 0;
        for (x, shadow_hash, vertices, indices) in [
            (5, 0x865a_897c_8970_7780, 1906, 2771),
            (6, 0x865a_897c_8a70_7780, 228, 343),
        ] {
            let cell = HawaiiSectorCell::new(3,2,x,7).unwrap();
            let bytes = std::fs::read(root.join(cell.bank_relative_path())).unwrap();
            let evidence = sector_road_evidence(cell,&bytes).unwrap();
            let matching: Vec<_> = evidence.iter().filter(|p| p.material_hash == 0x4554_414d_9082_98a4 && p.detail_hash == 0x0030_305f_445f_3552).collect();
            assert!(!matching.is_empty(), "cell {cell:?}");
            for item in matching {
                println!("{item:?}");
                assert_eq!(item.shadow_hash, Some(shadow_hash));
                assert_eq!((item.native_draw.primitive_type, item.native_draw.vertex_count, item.native_draw.index_count), (4, vertices, indices));
                assert!(item.world_min.iter().chain(item.world_max.iter()).all(|v| v.is_finite()));
                assert_eq!(item.faces.upward + item.faces.downward + item.faces.steep + item.faces.degenerate, item.decoded_indices / 3);
            }
            found += 1;
        }
        assert_eq!(found,2);
    }
}
