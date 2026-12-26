use std::error::Error;
use std::fmt;

use crate::render_file::{FourCc, RenderFile, RenderFileError, RenderSection};

const KIND_3DG: FourCc = FourCc::from_bytes(*b".3DG");
const KIND_GEOMETRY_ARRAY: FourCc = FourCc::from_bytes(*b"GEOA");
const KIND_HASH: FourCc = FourCc::from_bytes(*b"HASH");
const KIND_GEOMETRY: FourCc = FourCc::from_bytes(*b"GEOM");
const KIND_PRIMITIVE: FourCc = FourCc::from_bytes(*b"PRIM");
const KIND_GEOMETRY_BUFFER: FourCc = FourCc::from_bytes(*b"DLST");
const KIND_VERTEX_BUFFER: FourCc = FourCc::from_bytes(*b"DXVB");
const KIND_INDEX_BUFFER: FourCc = FourCc::from_bytes(*b"DXIB");
const HASH_ENTRY_LEN: usize = 16;
const RENDER_SECTION_HEADER_LEN: u32 = 16;
const PRIMITIVE_FIXED_LEN: usize = 0x78;
const GEOMETRY_BUFFER_DATA_OFFSET: usize = 0x50;
const PRIMITIVE_TYPE_TRIANGLE: u8 = 3;
const PRIMITIVE_TYPE_TRIANGLE_STRIP: u8 = 4;
const PRIMITIVE_TYPE_TRIANGLE_FAN: u8 = 5;
const VERTEX_STREAMS_OFFSET: usize = 0x30;
const VERTEX_STREAM_COUNT: usize = 13;
const VERTEX_STREAM_LEN: usize = 4;
const PRIMITIVE_TYPE_HEIGHTMAP: u8 = 7;

#[derive(Debug)]
pub struct HeightmapGeometry<'a> {
    pub hashcode: u64,
    pub geometry_section_offset: u32,
    pub primitive_section_offset: u32,
    pub flags: u32,
    pub material_id: u16,
    pub num_vertices: u32,
    height_bytes: &'a [u8],
}

impl<'a> HeightmapGeometry<'a> {
    pub fn height(&self, index: usize) -> Option<f32> {
        let offset = index.checked_mul(4)?;
        let bytes = self.height_bytes.get(offset..offset.checked_add(4)?)?;
        Some(f32::from_le_bytes(bytes.try_into().unwrap()))
    }

    pub fn heights(&self) -> impl ExactSizeIterator<Item = f32> + '_ {
        self.height_bytes
            .chunks_exact(4)
            .map(|bytes| f32::from_le_bytes(bytes.try_into().unwrap()))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GeometryReference {
    pub hashcode: u64,
    pub section_offset: u32,
}

/// Native PRIM draw-range fields, unchanged by file-to-runtime relocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct NativeDrawRange {
    pub primitive_type: u8,
    pub num_bones: u8,
    pub material_id: u16,
    pub index_type: u16,
    pub vertex_offset: u32,
    pub vertex_count: u32,
    pub index_offset: u32,
    pub index_count: u32,
}

impl NativeDrawRange {
    pub const PAYLOAD_LEN: usize = 48;

    pub fn from_primitive_payload(payload: &[u8]) -> Option<Self> {
        if payload.len() < Self::PAYLOAD_LEN {
            return None;
        }
        Some(Self {
            primitive_type: payload[4],
            num_bones: payload[25],
            material_id: read_u16(payload, 26),
            index_type: read_u16(payload, 28),
            vertex_offset: read_u32(payload, 32),
            vertex_count: read_u32(payload, 36),
            index_offset: read_u32(payload, 40),
            index_count: read_u32(payload, 44),
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct TrianglePrimitive {
    pub material_id: u16,
    pub native_draw: NativeDrawRange,
    pub primitive_section_offset: u32,
    pub vertex_start: u32,
    pub vertex_count: u32,
    pub index_start: u32,
    pub index_count: u32,
    pub normals: Vec<[f32; 3]>,
    pub uv_sets: Vec<Vec<[f32; 2]>>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct TriangleMesh {
    pub vertices: Vec<[f32; 3]>,
    pub indices: Vec<u32>,
    pub skipped_primitives: usize,
    pub primitives: Vec<TrianglePrimitive>,
}

#[derive(Debug)]
pub struct Geometry3Dg<'a> {
    file: RenderFile<'a>,
    geometries: Vec<GeometryReference>,
    heightmaps: Vec<HeightmapGeometry<'a>>,
}

impl<'a> Geometry3Dg<'a> {
    pub fn parse(bytes: &'a [u8]) -> Result<Self, Geometry3DgError> {
        let file = RenderFile::parse(bytes).map_err(Geometry3DgError::RenderFile)?;
        if file.header().kind != KIND_3DG {
            return Err(Geometry3DgError::InvalidKind(file.header().kind));
        }

        let geometry_array = file
            .find_first(KIND_GEOMETRY_ARRAY)
            .ok_or(Geometry3DgError::MissingGeometryArray)?;
        let hashes = geometry_array
            .children()
            .iter()
            .find(|section| section.kind == KIND_HASH)
            .ok_or(Geometry3DgError::MissingGeometryHashTable)?;
        let hash_bytes = hashes.direct_data();
        if !hash_bytes.len().is_multiple_of(HASH_ENTRY_LEN) {
            return Err(Geometry3DgError::InvalidHashTableSize(hash_bytes.len()));
        }

        let mut geometries = Vec::new();
        let mut heightmaps = Vec::new();
        for record in hash_bytes.chunks_exact(HASH_ENTRY_LEN) {
            let hashcode = read_u64(record, 0);
            let geometry_offset = read_u32(record, 8);
            let geometry = file.section_at_offset(geometry_offset).ok_or(
                Geometry3DgError::MissingHashTarget {
                    hashcode,
                    offset: geometry_offset,
                },
            )?;
            if geometry.kind != KIND_GEOMETRY {
                return Err(Geometry3DgError::UnexpectedGeometryKind {
                    hashcode,
                    offset: geometry_offset,
                    kind: geometry.kind,
                });
            }
            geometries.push(GeometryReference {
                hashcode,
                section_offset: geometry_offset,
            });

            let primitive_offset = geometry_offset
                .checked_add(RENDER_SECTION_HEADER_LEN)
                .ok_or(Geometry3DgError::PrimitiveOffsetOverflow { geometry_offset })?;
            let primitive = file.section_at_offset(primitive_offset).ok_or(
                Geometry3DgError::MissingPrimitive {
                    hashcode,
                    offset: primitive_offset,
                },
            )?;
            if primitive.kind != KIND_PRIMITIVE {
                return Err(Geometry3DgError::UnexpectedPrimitiveKind {
                    hashcode,
                    offset: primitive_offset,
                    kind: primitive.kind,
                });
            }

            let payload = primitive.direct_data();
            if payload.len() < PRIMITIVE_FIXED_LEN {
                return Err(Geometry3DgError::PrimitiveTooSmall {
                    hashcode,
                    offset: primitive_offset,
                    actual: payload.len(),
                });
            }
            if payload[4] != PRIMITIVE_TYPE_HEIGHTMAP {
                continue;
            }

            let attribute_count = vertex_attribute_count(payload);
            if attribute_count == 0 || payload[VERTEX_STREAMS_OFFSET] == 0 {
                return Err(Geometry3DgError::HeightmapMissingPositionStream {
                    hashcode,
                    offset: primitive_offset,
                });
            }
            let offsets_len = attribute_count.checked_mul(4).ok_or(
                Geometry3DgError::PrimitiveAttributeOverflow {
                    hashcode,
                    offset: primitive_offset,
                },
            )?;
            let minimum_len = PRIMITIVE_FIXED_LEN.checked_add(offsets_len).ok_or(
                Geometry3DgError::PrimitiveAttributeOverflow {
                    hashcode,
                    offset: primitive_offset,
                },
            )?;
            if payload.len() < minimum_len {
                return Err(Geometry3DgError::PrimitiveOffsetsTruncated {
                    hashcode,
                    offset: primitive_offset,
                    expected: minimum_len,
                    actual: payload.len(),
                });
            }

            let num_vertices = read_u32(payload, 36);
            let heights_offset = read_u32(payload, PRIMITIVE_FIXED_LEN) as usize;
            let heights_len = usize::try_from(num_vertices)
                .ok()
                .and_then(|count| count.checked_mul(4))
                .ok_or(Geometry3DgError::HeightDataOverflow {
                    hashcode,
                    num_vertices,
                })?;
            let heights_end = heights_offset.checked_add(heights_len).ok_or(
                Geometry3DgError::HeightDataOverflow {
                    hashcode,
                    num_vertices,
                },
            )?;
            let height_bytes = file.bytes().get(heights_offset..heights_end).ok_or(
                Geometry3DgError::HeightDataOutOfBounds {
                    hashcode,
                    offset: heights_offset,
                    len: heights_len,
                    file_len: file.bytes().len(),
                },
            )?;

            for (index, value) in height_bytes
                .chunks_exact(4)
                .map(|bytes| f32::from_le_bytes(bytes.try_into().unwrap()))
                .enumerate()
            {
                if !value.is_finite() {
                    return Err(Geometry3DgError::NonFiniteHeight {
                        hashcode,
                        index,
                        value,
                    });
                }
            }

            heightmaps.push(HeightmapGeometry {
                hashcode,
                geometry_section_offset: geometry_offset,
                primitive_section_offset: primitive_offset,
                flags: read_u32(payload, 0),
                material_id: read_u16(payload, 26),
                num_vertices,
                height_bytes,
            });
        }

        Ok(Self {
            file,
            geometries,
            heightmaps,
        })
    }

    pub fn geometries(&self) -> &[GeometryReference] {
        &self.geometries
    }

    pub fn heightmaps(&self) -> &[HeightmapGeometry<'a>] {
        &self.heightmaps
    }

    pub fn heightmap_for_hash(&self, hashcode: u64) -> Option<&HeightmapGeometry<'a>> {
        self.heightmaps
            .iter()
            .find(|heightmap| heightmap.hashcode == hashcode)
    }

    pub fn triangle_mesh_for_hash(
        &self,
        hashcode: u64,
        num_primitives: u32,
    ) -> Result<Option<TriangleMesh>, Geometry3DgError> {
        let Some(geometry) = self
            .geometries
            .iter()
            .find(|geometry| geometry.hashcode == hashcode)
        else {
            return Ok(None);
        };
        let _geometry_section = self.file.section_at_offset(geometry.section_offset).ok_or(
            Geometry3DgError::MissingHashTarget {
                hashcode,
                offset: geometry.section_offset,
            },
        )?;
        let mut primitive_offset = geometry
            .section_offset
            .checked_add(RENDER_SECTION_HEADER_LEN)
            .ok_or(Geometry3DgError::PrimitiveOffsetOverflow {
                geometry_offset: geometry.section_offset,
            })?;
        let mut mesh = TriangleMesh::default();

        for primitive_index in 0..num_primitives {
            let primitive = self.file.section_at_offset(primitive_offset).ok_or(
                Geometry3DgError::MissingObjectPrimitive {
                    hashcode,
                    primitive_index,
                    offset: primitive_offset,
                },
            )?;
            if primitive.kind != KIND_PRIMITIVE {
                return Err(Geometry3DgError::UnexpectedObjectPrimitiveKind {
                    hashcode,
                    primitive_index,
                    offset: primitive_offset,
                    kind: primitive.kind,
                });
            }
            append_triangle_primitive(&self.file, hashcode, primitive_index, primitive, &mut mesh)?;
            primitive_offset = primitive_offset.checked_add(primitive.size).ok_or(
                Geometry3DgError::ObjectPrimitiveOffsetOverflow {
                    hashcode,
                    primitive_index,
                },
            )?;
        }

        Ok(Some(mesh))
    }
}

fn append_triangle_primitive(
    file: &RenderFile<'_>,
    hashcode: u64,
    primitive_index: u32,
    primitive: &RenderSection<'_>,
    mesh: &mut TriangleMesh,
) -> Result<(), Geometry3DgError> {
    let payload = primitive.direct_data();
    if payload.len() < PRIMITIVE_FIXED_LEN {
        return Err(Geometry3DgError::ObjectPrimitiveTooSmall {
            hashcode,
            primitive_index,
            offset: primitive.offset,
            actual: payload.len(),
        });
    }

    let Some(native_draw) = NativeDrawRange::from_primitive_payload(payload) else {
        return Err(Geometry3DgError::ObjectPrimitiveTooSmall {
            hashcode,
            primitive_index,
            offset: primitive.offset,
            actual: payload.len(),
        });
    };
    let primitive_type = native_draw.primitive_type;
    let num_bones = native_draw.num_bones;
    let material_id = native_draw.material_id;
    let num_vertices = native_draw.vertex_count;
    let num_indices = native_draw.index_count;
    // The decoded streams are zero-based. The observed retail group-5/14 corpus
    // has zero native minima; a nonzero minimum needs verified stream rebasing.
    if native_draw.vertex_offset != 0 {
        mesh.skipped_primitives += 1;
        return Ok(());
    }
    if num_bones != 0
        || num_vertices == 0
        || num_indices == 0
        || !matches!(
            primitive_type,
            PRIMITIVE_TYPE_TRIANGLE | PRIMITIVE_TYPE_TRIANGLE_STRIP | PRIMITIVE_TYPE_TRIANGLE_FAN
        )
    {
        mesh.skipped_primitives += 1;
        return Ok(());
    }

    let attribute_count = vertex_attribute_count(payload);
    let offsets_len =
        attribute_count
            .checked_mul(4)
            .ok_or(Geometry3DgError::PrimitiveAttributeOverflow {
                hashcode,
                offset: primitive.offset,
            })?;
    let required_payload = PRIMITIVE_FIXED_LEN.checked_add(offsets_len).ok_or(
        Geometry3DgError::PrimitiveAttributeOverflow {
            hashcode,
            offset: primitive.offset,
        },
    )?;
    if payload.len() < required_payload || payload[VERTEX_STREAMS_OFFSET] == 0 {
        mesh.skipped_primitives += 1;
        return Ok(());
    }

    let position_format = payload[VERTEX_STREAMS_OFFSET + 1];
    let position_stride = match position_format {
        0 => 12usize,
        1 => 8usize,
        7 => 16usize,
        _ => {
            mesh.skipped_primitives += 1;
            return Ok(());
        }
    };
    let position_offset = read_u32(payload, PRIMITIVE_FIXED_LEN) as usize;
    let normal_stream_offset = VERTEX_STREAMS_OFFSET + VERTEX_STREAM_LEN;
    let normal_count = payload[normal_stream_offset] as usize;
    let normal_format = payload[normal_stream_offset + 1];
    let normal_attribute_start = payload[VERTEX_STREAMS_OFFSET] as usize;
    let uv_stream_offset = VERTEX_STREAMS_OFFSET + 4 * VERTEX_STREAM_LEN;
    let uv_count = payload[uv_stream_offset] as usize;
    let uv_format = payload[uv_stream_offset + 1];
    let uv_attribute_start: usize = (0..4)
        .map(|index| payload[VERTEX_STREAMS_OFFSET + index * VERTEX_STREAM_LEN] as usize)
        .sum();
    let vertex_buffer_offset = read_u32(payload, 12);
    let index_buffer_offset = read_u32(payload, 8);
    let vertex_buffer = file.section_at_offset(vertex_buffer_offset).ok_or(
        Geometry3DgError::MissingGeometryBuffer {
            hashcode,
            primitive_index,
            role: "vertex",
            offset: vertex_buffer_offset,
        },
    )?;
    let index_buffer = file.section_at_offset(index_buffer_offset).ok_or(
        Geometry3DgError::MissingGeometryBuffer {
            hashcode,
            primitive_index,
            role: "index",
            offset: index_buffer_offset,
        },
    )?;

    for (role, buffer, expected_stream_kind) in [
        ("vertex", vertex_buffer, KIND_VERTEX_BUFFER),
        ("index", index_buffer, KIND_INDEX_BUFFER),
    ] {
        if buffer.kind != KIND_GEOMETRY_BUFFER && buffer.kind != expected_stream_kind {
            return Err(Geometry3DgError::UnexpectedGeometryBufferKind {
                hashcode,
                primitive_index,
                role,
                offset: buffer.offset,
                kind: buffer.kind,
            });
        }
        if buffer.raw().len() < GEOMETRY_BUFFER_DATA_OFFSET {
            return Err(Geometry3DgError::GeometryBufferTooSmall {
                hashcode,
                primitive_index,
                role,
                offset: buffer.offset,
                actual: buffer.raw().len(),
            });
        }
    }
    let vertex_data = &vertex_buffer.raw()[GEOMETRY_BUFFER_DATA_OFFSET..];
    let index_data = &index_buffer.raw()[GEOMETRY_BUFFER_DATA_OFFSET..];

    let vertex_count =
        usize::try_from(num_vertices).map_err(|_| Geometry3DgError::MeshSizeOverflow {
            hashcode,
            primitive_index,
        })?;
    let position_bytes = vertex_count
        .checked_mul(position_stride)
        .and_then(|len| position_offset.checked_add(len))
        .ok_or(Geometry3DgError::MeshSizeOverflow {
            hashcode,
            primitive_index,
        })?;
    if position_bytes > vertex_data.len() {
        return Err(Geometry3DgError::PrimitiveDataOutOfBounds {
            hashcode,
            primitive_index,
            role: "position",
            end: position_bytes,
            available: vertex_data.len(),
        });
    }

    let base_vertex =
        u32::try_from(mesh.vertices.len()).map_err(|_| Geometry3DgError::MeshSizeOverflow {
            hashcode,
            primitive_index,
        })?;
    mesh.vertices.len().checked_add(vertex_count)
        .and_then(|count| u32::try_from(count).ok())
        .ok_or(Geometry3DgError::MeshSizeOverflow { hashcode, primitive_index })?;
    mesh.vertices.try_reserve(vertex_count)
        .map_err(|_| Geometry3DgError::MeshSizeOverflow { hashcode, primitive_index })?;
    for vertex_index in 0..vertex_count {
        let offset = position_offset + vertex_index * position_stride;
        let position = match position_format {
            0 | 7 => [
                read_f32(vertex_data, offset),
                read_f32(vertex_data, offset + 4),
                read_f32(vertex_data, offset + 8),
            ],
            1 => [
                half_to_f32(read_u16(vertex_data, offset)),
                half_to_f32(read_u16(vertex_data, offset + 2)),
                half_to_f32(read_u16(vertex_data, offset + 4)),
            ],
            _ => unreachable!(),
        };
        if position.iter().any(|value| !value.is_finite()) {
            return Err(Geometry3DgError::NonFiniteVertex {
                hashcode,
                primitive_index,
                vertex_index,
            });
        }
        mesh.vertices.push(position);
    }

    let mut normals = Vec::new();
    if normal_count != 0 && normal_format == 6 {
        let normal_offset =
            read_u32(payload, PRIMITIVE_FIXED_LEN + normal_attribute_start * 4) as usize;
        let normal_end = normal_offset
            .checked_add(vertex_count.checked_mul(12).ok_or(
                Geometry3DgError::MeshSizeOverflow {
                    hashcode,
                    primitive_index,
                },
            )?)
            .ok_or(Geometry3DgError::MeshSizeOverflow {
                hashcode,
                primitive_index,
            })?;
        if normal_end > vertex_data.len() {
            return Err(Geometry3DgError::PrimitiveDataOutOfBounds {
                hashcode,
                primitive_index,
                role: "normal",
                end: normal_end,
                available: vertex_data.len(),
            });
        }
        normals.try_reserve(vertex_count)
            .map_err(|_| Geometry3DgError::MeshSizeOverflow { hashcode, primitive_index })?;
        for vertex_index in 0..vertex_count {
            let offset = normal_offset + vertex_index * 12;
            let normal = [
                read_f32(vertex_data, offset),
                read_f32(vertex_data, offset + 4),
                read_f32(vertex_data, offset + 8),
            ];
            if normal.iter().any(|value| !value.is_finite()) {
                return Err(Geometry3DgError::NonFiniteVertex {
                    hashcode,
                    primitive_index,
                    vertex_index,
                });
            }
            normals.push(normal);
        }
    }

    let uv_stride = match uv_format {
        0x0c => Some(8usize),
        0x0d | 0x0e => Some(4usize),
        _ => None,
    };
    let mut uv_sets = Vec::new();
    if uv_count != 0
        && let Some(uv_stride) = uv_stride
    {
        uv_sets.reserve(uv_count);
        for uv_index in 0..uv_count {
            let attribute_index = uv_attribute_start + uv_index;
            let uv_offset = read_u32(payload, PRIMITIVE_FIXED_LEN + attribute_index * 4) as usize;
            let uv_end = uv_offset
                .checked_add(vertex_count.checked_mul(uv_stride).ok_or(
                    Geometry3DgError::MeshSizeOverflow {
                        hashcode,
                        primitive_index,
                    },
                )?)
                .ok_or(Geometry3DgError::MeshSizeOverflow {
                    hashcode,
                    primitive_index,
                })?;
            if uv_end > vertex_data.len() {
                return Err(Geometry3DgError::PrimitiveDataOutOfBounds {
                    hashcode,
                    primitive_index,
                    role: "uv",
                    end: uv_end,
                    available: vertex_data.len(),
                });
            }
            let mut values = Vec::new();
            values.try_reserve_exact(vertex_count)
                .map_err(|_| Geometry3DgError::MeshSizeOverflow { hashcode, primitive_index })?;
            for vertex_index in 0..vertex_count {
                let offset = uv_offset + vertex_index * uv_stride;
                let uv = match uv_format {
                    0x0c => [
                        read_f32(vertex_data, offset),
                        read_f32(vertex_data, offset + 4),
                    ],
                    0x0d => [
                        snorm_i16_to_f32(read_i16(vertex_data, offset)),
                        snorm_i16_to_f32(read_i16(vertex_data, offset + 2)),
                    ],
                    0x0e => [
                        half_to_f32(read_u16(vertex_data, offset)),
                        half_to_f32(read_u16(vertex_data, offset + 2)),
                    ],
                    _ => unreachable!(),
                };
                if uv.iter().any(|value| !value.is_finite()) {
                    return Err(Geometry3DgError::NonFiniteVertex {
                        hashcode,
                        primitive_index,
                        vertex_index,
                    });
                }
                values.push(uv);
            }
            uv_sets.push(values);
        }
    }

    let index_stride = match native_draw.index_type {
        0 => 4usize,
        1 => 2usize,
        _ => {
            mesh.vertices.truncate(base_vertex as usize);
            mesh.skipped_primitives += 1;
            return Ok(());
        }
    };
    let first_index =
        usize::try_from(native_draw.index_offset).map_err(|_| Geometry3DgError::MeshSizeOverflow {
            hashcode,
            primitive_index,
        })?;
    let index_count =
        usize::try_from(num_indices).map_err(|_| Geometry3DgError::MeshSizeOverflow {
            hashcode,
            primitive_index,
        })?;
    let index_end = first_index
        .checked_add(index_count)
        .and_then(|count| count.checked_mul(index_stride))
        .ok_or(Geometry3DgError::MeshSizeOverflow {
            hashcode,
            primitive_index,
        })?;
    if index_end > index_data.len() {
        return Err(Geometry3DgError::PrimitiveDataOutOfBounds {
            hashcode,
            primitive_index,
            role: "index",
            end: index_end,
            available: index_data.len(),
        });
    }

    let read_index = |at: usize| -> u32 {
        let offset = at * index_stride;
        if index_stride == 2 {
            u32::from(read_u16(index_data, offset))
        } else {
            read_u32(index_data, offset)
        }
    };
    let triangle_count = match primitive_type {
        PRIMITIVE_TYPE_TRIANGLE => index_count / 3,
        PRIMITIVE_TYPE_TRIANGLE_STRIP | PRIMITIVE_TYPE_TRIANGLE_FAN => {
            index_count.saturating_sub(2)
        }
        _ => 0,
    };
    let index_start =
        u32::try_from(mesh.indices.len()).map_err(|_| Geometry3DgError::MeshSizeOverflow {
            hashcode,
            primitive_index,
        })?;
    let append_indices = triangle_count.checked_mul(3)
        .ok_or(Geometry3DgError::MeshSizeOverflow { hashcode, primitive_index })?;
    mesh.indices.len().checked_add(append_indices)
        .and_then(|count| u32::try_from(count).ok())
        .ok_or(Geometry3DgError::MeshSizeOverflow { hashcode, primitive_index })?;
    mesh.indices.try_reserve(append_indices)
        .map_err(|_| Geometry3DgError::MeshSizeOverflow { hashcode, primitive_index })?;
    for triangle in 0..triangle_count {
        let (i0, mut i1, mut i2) = match primitive_type {
            PRIMITIVE_TYPE_TRIANGLE => (
                read_index(first_index + triangle * 3),
                read_index(first_index + triangle * 3 + 1),
                read_index(first_index + triangle * 3 + 2),
            ),
            PRIMITIVE_TYPE_TRIANGLE_STRIP => (
                read_index(first_index + triangle),
                read_index(first_index + triangle + 1),
                read_index(first_index + triangle + 2),
            ),
            PRIMITIVE_TYPE_TRIANGLE_FAN => (
                read_index(first_index),
                read_index(first_index + triangle + 1),
                read_index(first_index + triangle + 2),
            ),
            _ => unreachable!(),
        };
        if primitive_type == PRIMITIVE_TYPE_TRIANGLE_STRIP && triangle & 1 != 0 {
            std::mem::swap(&mut i1, &mut i2);
        }
        if let Some(invalid_index) = [i0, i1, i2].into_iter().find(|&index| index >= num_vertices) {
            return Err(Geometry3DgError::PrimitiveIndexOutOfRange {
                hashcode, primitive_index, index: invalid_index, vertex_count: num_vertices,
            });
        }
        if i0 == i1 || i1 == i2 || i0 == i2 {
            continue;
        }
        mesh.indices
            .extend_from_slice(&[base_vertex + i0, base_vertex + i1, base_vertex + i2]);
    }
    let index_count = u32::try_from(mesh.indices.len())
        .map_err(|_| Geometry3DgError::MeshSizeOverflow {
            hashcode,
            primitive_index,
        })?
        .saturating_sub(index_start);
    mesh.primitives.push(TrianglePrimitive {
        material_id,
        native_draw,
        primitive_section_offset: primitive.offset,
        vertex_start: base_vertex,
        vertex_count: num_vertices,
        index_start,
        index_count,
        normals,
        uv_sets,
    });

    Ok(())
}

fn read_i16(bytes: &[u8], offset: usize) -> i16 {
    i16::from_le_bytes(bytes[offset..offset + 2].try_into().unwrap())
}

fn snorm_i16_to_f32(value: i16) -> f32 {
    (f32::from(value) / 32767.0).max(-1.0)
}

fn half_to_f32(half: u16) -> f32 {
    let sign = u32::from(half >> 15) << 31;
    let exponent = i32::from((half >> 10) & 0x1f);
    let mut mantissa = u32::from(half & 0x3ff);

    if exponent == 0 {
        if mantissa == 0 {
            return f32::from_bits(sign);
        }
        let mut unbiased = -14i32;
        while mantissa & 0x400 == 0 {
            mantissa <<= 1;
            unbiased -= 1;
        }
        mantissa &= 0x3ff;
        let exponent32 = u32::try_from(unbiased + 127).expect("half exponent fits f32");
        return f32::from_bits(sign | (exponent32 << 23) | (mantissa << 13));
    }
    if exponent == 0x1f {
        return f32::from_bits(sign | 0x7f80_0000 | (mantissa << 13));
    }

    let exponent32 = u32::try_from(exponent - 15 + 127).expect("half exponent fits f32");
    f32::from_bits(sign | (exponent32 << 23) | (mantissa << 13))
}

#[derive(Debug)]
pub enum Geometry3DgError {
    RenderFile(RenderFileError),
    InvalidKind(FourCc),
    MissingGeometryArray,
    MissingGeometryHashTable,
    InvalidHashTableSize(usize),
    MissingHashTarget {
        hashcode: u64,
        offset: u32,
    },
    UnexpectedGeometryKind {
        hashcode: u64,
        offset: u32,
        kind: FourCc,
    },
    PrimitiveOffsetOverflow {
        geometry_offset: u32,
    },
    MissingPrimitive {
        hashcode: u64,
        offset: u32,
    },
    UnexpectedPrimitiveKind {
        hashcode: u64,
        offset: u32,
        kind: FourCc,
    },
    PrimitiveTooSmall {
        hashcode: u64,
        offset: u32,
        actual: usize,
    },
    HeightmapMissingPositionStream {
        hashcode: u64,
        offset: u32,
    },
    PrimitiveAttributeOverflow {
        hashcode: u64,
        offset: u32,
    },
    PrimitiveOffsetsTruncated {
        hashcode: u64,
        offset: u32,
        expected: usize,
        actual: usize,
    },
    HeightDataOverflow {
        hashcode: u64,
        num_vertices: u32,
    },
    HeightDataOutOfBounds {
        hashcode: u64,
        offset: usize,
        len: usize,
        file_len: usize,
    },
    NonFiniteHeight {
        hashcode: u64,
        index: usize,
        value: f32,
    },
    MissingObjectPrimitive {
        hashcode: u64,
        primitive_index: u32,
        offset: u32,
    },
    UnexpectedObjectPrimitiveKind {
        hashcode: u64,
        primitive_index: u32,
        offset: u32,
        kind: FourCc,
    },
    ObjectPrimitiveOffsetOverflow {
        hashcode: u64,
        primitive_index: u32,
    },
    ObjectPrimitiveTooSmall {
        hashcode: u64,
        primitive_index: u32,
        offset: u32,
        actual: usize,
    },
    MissingGeometryBuffer {
        hashcode: u64,
        primitive_index: u32,
        role: &'static str,
        offset: u32,
    },
    UnexpectedGeometryBufferKind {
        hashcode: u64,
        primitive_index: u32,
        role: &'static str,
        offset: u32,
        kind: FourCc,
    },
    GeometryBufferTooSmall {
        hashcode: u64,
        primitive_index: u32,
        role: &'static str,
        offset: u32,
        actual: usize,
    },
    MeshSizeOverflow {
        hashcode: u64,
        primitive_index: u32,
    },
    PrimitiveDataOutOfBounds {
        hashcode: u64,
        primitive_index: u32,
        role: &'static str,
        end: usize,
        available: usize,
    },
    PrimitiveIndexOutOfRange { hashcode: u64, primitive_index: u32, index: u32, vertex_count: u32 },
    NonFiniteVertex {
        hashcode: u64,
        primitive_index: u32,
        vertex_index: usize,
    },
}

impl fmt::Display for Geometry3DgError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RenderFile(error) => write!(f, "3DG render file: {error}"),
            Self::InvalidKind(kind) => write!(f, "expected .3DG render file, got {kind}"),
            Self::MissingGeometryArray => f.write_str("3DG has no GEOA section"),
            Self::MissingGeometryHashTable => f.write_str("3DG GEOA has no HASH section"),
            Self::InvalidHashTableSize(size) => {
                write!(f, "3DG geometry HASH payload has invalid size {size}")
            }
            Self::MissingHashTarget { hashcode, offset } => write!(
                f,
                "3DG geometry hash 0x{hashcode:016x} points to missing section 0x{offset:x}"
            ),
            Self::UnexpectedGeometryKind {
                hashcode,
                offset,
                kind,
            } => write!(
                f,
                "3DG geometry hash 0x{hashcode:016x} points to {kind} at 0x{offset:x}, expected GEOM"
            ),
            Self::PrimitiveOffsetOverflow { geometry_offset } => write!(
                f,
                "3DG GEOM at 0x{geometry_offset:x} primitive offset overflows"
            ),
            Self::MissingPrimitive { hashcode, offset } => write!(
                f,
                "3DG geometry 0x{hashcode:016x} has no adjacent primitive at 0x{offset:x}"
            ),
            Self::UnexpectedPrimitiveKind {
                hashcode,
                offset,
                kind,
            } => write!(
                f,
                "3DG geometry 0x{hashcode:016x} expected PRIM at 0x{offset:x}, got {kind}"
            ),
            Self::PrimitiveTooSmall {
                hashcode,
                offset,
                actual,
            } => write!(
                f,
                "3DG heightmap primitive 0x{hashcode:016x} at 0x{offset:x} is too small: {actual} bytes"
            ),
            Self::HeightmapMissingPositionStream { hashcode, offset } => write!(
                f,
                "3DG heightmap primitive 0x{hashcode:016x} at 0x{offset:x} has no position stream"
            ),
            Self::PrimitiveAttributeOverflow { hashcode, offset } => write!(
                f,
                "3DG primitive 0x{hashcode:016x} at 0x{offset:x} attribute table overflows"
            ),
            Self::PrimitiveOffsetsTruncated {
                hashcode,
                offset,
                expected,
                actual,
            } => write!(
                f,
                "3DG primitive 0x{hashcode:016x} at 0x{offset:x} needs {expected} bytes for attribute offsets, got {actual}"
            ),
            Self::HeightDataOverflow {
                hashcode,
                num_vertices,
            } => write!(
                f,
                "3DG heightmap 0x{hashcode:016x} height byte count overflows for {num_vertices} vertices"
            ),
            Self::HeightDataOutOfBounds {
                hashcode,
                offset,
                len,
                file_len,
            } => write!(
                f,
                "3DG heightmap 0x{hashcode:016x} heights 0x{offset:x}..0x{:x} exceed {file_len}-byte file",
                offset.saturating_add(*len)
            ),
            Self::NonFiniteHeight {
                hashcode,
                index,
                value,
            } => write!(
                f,
                "3DG heightmap 0x{hashcode:016x} has non-finite height {value} at vertex {index}"
            ),
            Self::MissingObjectPrimitive {
                hashcode,
                primitive_index,
                offset,
            } => write!(
                f,
                "3DG object 0x{hashcode:016x} primitive {primitive_index} is missing at 0x{offset:x}"
            ),
            Self::UnexpectedObjectPrimitiveKind {
                hashcode,
                primitive_index,
                offset,
                kind,
            } => write!(
                f,
                "3DG object 0x{hashcode:016x} primitive {primitive_index} at 0x{offset:x} is {kind}, expected PRIM"
            ),
            Self::ObjectPrimitiveOffsetOverflow {
                hashcode,
                primitive_index,
            } => write!(
                f,
                "3DG object 0x{hashcode:016x} primitive {primitive_index} offset overflows"
            ),
            Self::ObjectPrimitiveTooSmall {
                hashcode,
                primitive_index,
                offset,
                actual,
            } => write!(
                f,
                "3DG object 0x{hashcode:016x} primitive {primitive_index} at 0x{offset:x} is too small: {actual} bytes"
            ),
            Self::MissingGeometryBuffer {
                hashcode,
                primitive_index,
                role,
                offset,
            } => write!(
                f,
                "3DG object 0x{hashcode:016x} primitive {primitive_index} {role} buffer is missing at 0x{offset:x}"
            ),
            Self::UnexpectedGeometryBufferKind {
                hashcode,
                primitive_index,
                role,
                offset,
                kind,
            } => write!(
                f,
                "3DG object 0x{hashcode:016x} primitive {primitive_index} {role} buffer at 0x{offset:x} is {kind}, expected DLST"
            ),
            Self::GeometryBufferTooSmall {
                hashcode,
                primitive_index,
                role,
                offset,
                actual,
            } => write!(
                f,
                "3DG object 0x{hashcode:016x} primitive {primitive_index} {role} DLST at 0x{offset:x} is only {actual} bytes"
            ),
            Self::MeshSizeOverflow {
                hashcode,
                primitive_index,
            } => write!(
                f,
                "3DG object 0x{hashcode:016x} primitive {primitive_index} mesh size overflows"
            ),
            Self::PrimitiveDataOutOfBounds {
                hashcode,
                primitive_index,
                role,
                end,
                available,
            } => write!(
                f,
                "3DG object 0x{hashcode:016x} primitive {primitive_index} {role} data ends at {end}, beyond {available} bytes"
            ),
            Self::PrimitiveIndexOutOfRange { hashcode, primitive_index, index, vertex_count } => write!(
                f, "3DG object 0x{hashcode:016x} primitive {primitive_index} index {index} exceeds {vertex_count}-vertex range"
            ),
            Self::NonFiniteVertex {
                hashcode,
                primitive_index,
                vertex_index,
            } => write!(
                f,
                "3DG object 0x{hashcode:016x} primitive {primitive_index} has non-finite vertex {vertex_index}"
            ),
        }
    }
}

impl Error for Geometry3DgError {}

fn vertex_attribute_count(payload: &[u8]) -> usize {
    (0..VERTEX_STREAM_COUNT)
        .map(|index| payload[VERTEX_STREAMS_OFFSET + index * VERTEX_STREAM_LEN] as usize)
        .sum()
}

fn read_u16(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes(bytes[offset..offset + 2].try_into().unwrap())
}

fn read_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

fn read_f32(bytes: &[u8], offset: usize) -> f32 {
    f32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

fn read_u64(bytes: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes(bytes[offset..offset + 8].try_into().unwrap())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_u32(bytes: &mut [u8], offset: usize, value: u32) {
        bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    fn write_u64(bytes: &mut [u8], offset: usize, value: u64) {
        bytes[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
    }

    fn write_f32(bytes: &mut [u8], offset: usize, value: f32) {
        bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    #[test]
    fn resolves_heightmap_primitive_and_external_height_stream() {
        let geoa_size = 16 + 32 + 16 + 140;
        let height_section_offset = 16 + geoa_size;
        let height_section_size = 16 + 9 * 4;
        let file_size = height_section_offset + height_section_size;
        let mut bytes = vec![0u8; file_size];

        write_u32(&mut bytes, 8, file_size as u32);
        bytes[12..16].copy_from_slice(b".3DG");

        bytes[16..20].copy_from_slice(b"GEOA");
        write_u32(&mut bytes, 24, geoa_size as u32);
        write_u32(&mut bytes, 28, 16);

        bytes[32..36].copy_from_slice(b"HASH");
        write_u32(&mut bytes, 40, 32);
        write_u32(&mut bytes, 44, 32);
        write_u64(&mut bytes, 48, 0x1122_3344_5566_7788);
        write_u32(&mut bytes, 56, 64);

        bytes[64..68].copy_from_slice(b"GEOM");
        write_u32(&mut bytes, 72, 16);
        write_u32(&mut bytes, 76, 16);

        bytes[80..84].copy_from_slice(b"PRIM");
        write_u32(&mut bytes, 88, 140);
        write_u32(&mut bytes, 92, 140);
        let primitive = 96;
        bytes[primitive + 4] = PRIMITIVE_TYPE_HEIGHTMAP;
        write_u32(&mut bytes, primitive + 36, 9);
        bytes[primitive + VERTEX_STREAMS_OFFSET] = 1;
        let heights_offset = height_section_offset + 16;
        write_u32(
            &mut bytes,
            primitive + PRIMITIVE_FIXED_LEN,
            heights_offset as u32,
        );

        bytes[height_section_offset..height_section_offset + 4].copy_from_slice(b"DXVB");
        write_u32(
            &mut bytes,
            height_section_offset + 8,
            height_section_size as u32,
        );
        write_u32(
            &mut bytes,
            height_section_offset + 12,
            height_section_size as u32,
        );
        for index in 0..9 {
            write_f32(&mut bytes, heights_offset + index * 4, index as f32);
        }

        let geometry = Geometry3Dg::parse(&bytes).unwrap();
        let hmap = geometry.heightmap_for_hash(0x1122_3344_5566_7788).unwrap();
        assert_eq!(hmap.num_vertices, 9);
        assert_eq!(hmap.height(4), Some(4.0));
        assert_eq!(hmap.height(usize::MAX / 4), None);
        assert_eq!(
            hmap.heights().collect::<Vec<_>>(),
            (0..9).map(|v| v as f32).collect::<Vec<_>>()
        );
    }

    #[test]
    fn resolves_triangle_mesh_from_dx_vertex_and_index_buffers() {
        let geometry_hash = 0x8877_6655_4433_2211u64;
        let geoa_size = 16 + 32 + 16 + 144;
        let index_offset = 16 + geoa_size;
        let index_size = 96usize;
        let vertex_offset = index_offset + index_size;
        let vertex_size = 144usize;
        let file_size = vertex_offset + vertex_size;
        let mut bytes = vec![0u8; file_size];

        write_u32(&mut bytes, 8, file_size as u32);
        bytes[12..16].copy_from_slice(b".3DG");

        bytes[16..20].copy_from_slice(b"GEOA");
        write_u32(&mut bytes, 24, geoa_size as u32);
        write_u32(&mut bytes, 28, 16);

        bytes[32..36].copy_from_slice(b"HASH");
        write_u32(&mut bytes, 40, 32);
        write_u32(&mut bytes, 44, 32);
        write_u64(&mut bytes, 48, geometry_hash);
        write_u32(&mut bytes, 56, 64);

        bytes[64..68].copy_from_slice(b"GEOM");
        write_u32(&mut bytes, 72, 16);
        write_u32(&mut bytes, 76, 16);

        bytes[80..84].copy_from_slice(b"PRIM");
        write_u32(&mut bytes, 88, 144);
        write_u32(&mut bytes, 92, 144);
        let primitive = 96;
        bytes[primitive + 4] = PRIMITIVE_TYPE_TRIANGLE;
        write_u32(&mut bytes, primitive + 8, index_offset as u32);
        write_u32(&mut bytes, primitive + 12, vertex_offset as u32);
        bytes[primitive + 26..primitive + 28].copy_from_slice(&7u16.to_le_bytes());
        bytes[primitive + 28..primitive + 30].copy_from_slice(&1u16.to_le_bytes());
        write_u32(&mut bytes, primitive + 36, 3);
        write_u32(&mut bytes, primitive + 40, 0);
        write_u32(&mut bytes, primitive + 44, 3);
        bytes[primitive + VERTEX_STREAMS_OFFSET] = 1;
        bytes[primitive + VERTEX_STREAMS_OFFSET + 1] = 0;
        write_u32(&mut bytes, primitive + PRIMITIVE_FIXED_LEN, 0);
        let uv_stream = primitive + VERTEX_STREAMS_OFFSET + 4 * VERTEX_STREAM_LEN;
        bytes[uv_stream] = 1;
        bytes[uv_stream + 1] = 0x0c;
        write_u32(&mut bytes, primitive + PRIMITIVE_FIXED_LEN + 4, 36);

        bytes[index_offset..index_offset + 4].copy_from_slice(b"DXIB");
        write_u32(&mut bytes, index_offset + 8, index_size as u32);
        write_u32(&mut bytes, index_offset + 12, index_size as u32);
        let index_data = index_offset + GEOMETRY_BUFFER_DATA_OFFSET;
        for (index, value) in [0u16, 1, 2].into_iter().enumerate() {
            let offset = index_data + index * 2;
            bytes[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
        }

        bytes[vertex_offset..vertex_offset + 4].copy_from_slice(b"DXVB");
        write_u32(&mut bytes, vertex_offset + 8, vertex_size as u32);
        write_u32(&mut bytes, vertex_offset + 12, vertex_size as u32);
        let vertex_data = vertex_offset + GEOMETRY_BUFFER_DATA_OFFSET;
        for (vertex_index, position) in [[0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]
            .into_iter()
            .enumerate()
        {
            for (component, value) in position.into_iter().enumerate() {
                write_f32(
                    &mut bytes,
                    vertex_data + vertex_index * 12 + component * 4,
                    value,
                );
            }
        }
        for (vertex_index, uv) in [[0.0f32, 0.0], [1.0, 0.0], [0.0, 1.0]]
            .into_iter()
            .enumerate()
        {
            write_f32(&mut bytes, vertex_data + 36 + vertex_index * 8, uv[0]);
            write_f32(&mut bytes, vertex_data + 40 + vertex_index * 8, uv[1]);
        }

        let geometry = Geometry3Dg::parse(&bytes).unwrap();
        let mesh = geometry
            .triangle_mesh_for_hash(geometry_hash, 1)
            .unwrap()
            .unwrap();
        assert_eq!(
            mesh.vertices,
            vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]
        );
        assert_eq!(mesh.indices, vec![0, 1, 2]);
        assert_eq!(mesh.skipped_primitives, 0);
        assert_eq!(mesh.primitives.len(), 1);
        assert_eq!(mesh.primitives[0].material_id, 7);
        assert_eq!(mesh.primitives[0].vertex_start, 0);
        assert_eq!(mesh.primitives[0].vertex_count, 3);
        assert_eq!(mesh.primitives[0].index_start, 0);
        assert_eq!(mesh.primitives[0].index_count, 3);
        assert_eq!(
            mesh.primitives[0].uv_sets,
            vec![vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]]]
        );

        write_u32(&mut bytes, primitive + 32, 7);
        for (index, value) in [7u16, 8, 9].into_iter().enumerate() {
            let offset = index_data + index * 2;
            bytes[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
        }
        let geometry = Geometry3Dg::parse(&bytes).unwrap();
        let unsupported = geometry.triangle_mesh_for_hash(geometry_hash, 1).unwrap().unwrap();
        assert_eq!(unsupported.skipped_primitives, 1);
        assert!(unsupported.vertices.is_empty() && unsupported.indices.is_empty() && unsupported.primitives.is_empty());

        write_u32(&mut bytes, primitive + 32, 0);
        bytes[index_data..index_data + 2].copy_from_slice(&3u16.to_le_bytes());
        let geometry = Geometry3Dg::parse(&bytes).unwrap();
        assert!(matches!(
            geometry.triangle_mesh_for_hash(geometry_hash, 1),
            Err(Geometry3DgError::PrimitiveIndexOutOfRange { index: 3, vertex_count: 3, .. })
        ));
    }
}
