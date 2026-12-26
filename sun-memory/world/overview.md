---
description: Confirmed TDU 1.66A world grid, bank layout, research references, and the implementation boundary for the World Viewer.
---

# TDU world / World Viewer investigation

## Research references

External reverse-engineering projects are checked out as Git submodules under research/ and remain research references rather than runtime dependencies:

- research/opentdu — OpenTestDriveUnlimited, HEAD 540098d9cecc1b9ee4dacfb50314679a6e7ee7c6;
- research/tduf-next — TDUF.next, HEAD 707ff9f7742067e989cb231e66e6524c6475fbbe;
- research/tduf — legacy TDUF, HEAD f80b01251d60b34e8ef4c43f51492827a9e8b491.

Reference implementations are hypotheses/evidence, not canonical SunTDU behavior. Binary and spatial contracts must be checked against the local TDU 1.66A data before becoming canonical project code.

## Confirmed world grid

OpenTDU constructs the Hawaii streaming manager as StreamingManager(8, 8, 9, 11). The constructor arguments are numSubSectors, numSectors, numSubAreas, numAreas.

Therefore Hawaii has:

- 11 area columns, area x = 0..10;
- 9 area rows, area y = 0..8;
- 8 sector columns inside an area, sector x = 0..7;
- 8 sector rows inside an area, sector y = 0..7.

This matches the local game/Euro/Bnk/Level/Hawai tree: 99 area directories cover every 11 x 9 area cell, while real sector banks use the 0..7 range on both sector axes.

The local installation contains 2,857 Sector-*.bnk files. Not every theoretical sector cell has a bank; many peripheral/ocean cells are absent.

## Spatial transform

A sector cell is 768 world units (0x300) wide/deep.

For area_x, area_y, sector_x, sector_y:

```text
area_base_x = area_x * 8 * 768
area_base_z = area_y * 8 * 768

world_z = area_base_z + sector_y * 768
world_x = area_base_x + sector_x * 768

if sector_y is odd:
    world_x += 384
```

Sector rows are therefore staggered by half a sector along X. OpenTDU uses the inverse of the same transform in SectorManager::computeCell.

An area spans 8 * 768 = 6144 world units per axis before the odd-row stagger is applied.

Retail SectorManager::computeCell first validates the unstaggered area-grid X coordinate and only then applies the odd-row half-cell correction. The canonical inverse mirrors that ordering, including its outer-edge quirk: the final odd row geometrically extends one half-cell beyond the nominal 11-area width (x >= 67584), but that trailing half-cell is rejected by the retail area-grid precheck.

## Canonical local paths

Confirmed by both OpenTDU loading code and the local 1.66A installation:

```text
Level/Hawai/Hawai.bnk
Level/Hawai/HawaiSpt.bnk
Level/Hawai/CommonWorld.bnk
Level/Hawai/CommonWorldDiv2.bnk

Level/Hawai/Area-{ax}/Area-{ax}-{ay}/Area-{ax}-{ay}.bnk

Level/Hawai/Area-{ax}/Area-{ax}-{ay}/Sector-{ax}-{ay}-{sx}-{sy}.bnk
```

OpenTDU builds these names directly from area/sector cell coordinates before streaming.

## BNK evidence from real 1.66A files

The TDUF.next BNK Kaitai definition and OpenTDU BankInstance agree on the TDU1 bank structure:

- an 8-byte section wrapper precedes the 64-byte bank header;
- bank magic is KNAB in file byte order;
- the header owns offsets to entry table, per-entry type mapping, directory/index sections and packed data;
- TDU1 entry-table records are 16 bytes;
- the per-entry type mapping is two little-endian 16-bit values: first field is asset subtype, second field is asset group.

This was independently checked against three local banks.

### Hawai.bnk

Local size: 3,334,144 bytes, 10 entries.

It includes the global world render set and additional world streams. Confirmed group/subtype pairs include:

```text
group 0x0004 / subtype 0x0000
group 0x0004 / subtype 0x0001
group 0x0004 / subtype 0x0002
group 0x0004 / subtype 0x0003
group 0x0004 / subtype 0x001a
group 0x0004 / subtype 0x001c
group 0x0005 / subtype 0x0015
```

OpenTDU uses group 4, subtype 0x1a as the sector-name stream.

### Representative area bank

Area-4/Area-4-3/Area-4-3.bnk is 972,800 bytes and contains four render entries:

```text
group 4 / subtype 0 = 3DD scene
group 4 / subtype 1 = 3DG geometry
group 4 / subtype 2 = 2DM materials
group 4 / subtype 3 = 2DB texture
```

### Representative sector bank

Area-4/Area-4-3/Sector-4-3-0-0.bnk is 2,535,424 bytes and contains 19 entries.

The core terrain resources are:

```text
group 4 / subtype 0 = 3DD
group 4 / subtype 1 = 3DG
group 4 / subtype 2 = 2DM
group 4 / subtype 3 = 2DB (three entries in this sample)
```

The same sector also carries group-5 world streams used by OpenTDU for PMI/object placement, road data, impostors, electrical data, road patches and related sector-local systems.

OpenTDU SectorBank::instanciate is the best current reference for the semantic meaning of these group/subtype pairs, but every contract moved into SunTDU must still be verified against local files.

## Implemented canonical foundation

`crates/tdu-formats::bnk` owns a validated read-only TDU1 BNK parser. It exposes typed `(group, subtype)` entry identity and borrowed entry payloads without copying data. It validates header/version, declared file size, section bounds, non-overlapping entry/type tables and packed data in populated banks, table sizes and packed-entry ranges. The metadata boundary was checked across all 5,099 local `game/Euro/Bnk` banks (5,094 populated, 5 empty, zero overlap violations). Filename-tree resolution and CRC verification are intentionally not part of this slice.

Validation against the complete local Hawaii level tree succeeded for all 3,030 `.bnk` files: 3,030 parsed, 0 failed, covering 56,710 entries. Representative `Hawai.bnk`, area and sector output also matches the independent reference/Python investigation.

`crates/tdu-formats::render_file` now owns the common read-only RenderFile container used by `.3DD`, `.3DG`, `.2DM` and `.2DB`. It validates the 16-byte file header and recursively bounded 16-byte section tree while leaving on-disk relocation offsets untouched. Across the same local Hawaii corpus it parsed:

- 2,957 group-4 `.3DD` entries;
- 2,957 group-4 `.3DG` entries;
- 2,957 group-4 `.2DM` entries;
- 8,671 group-4 `.2DB` entries;

with 0 structural parse failures and 0 header-kind mismatches.

The existing `.2DB` parser was extended for the world textures inside Hawaii banks. All 8,671 world texture entries now validate and decode their base mip through the same canonical parser. Those textures are BC1 and use a header mip count that is one less than the complete stored mip chain; this distinction is now represented explicitly by `header_mip_count` versus inferred `mip_count`.

`crates/tdu-assets::world` now owns the confirmed Hawaii area/sector identity, canonical bank paths and staggered cell-to-world transform.

## Canonical terrain path

`crates/tdu-formats::scene_3dd` now decodes the OBJA/HASH heightmap object contract, including the HMAP grid fields and error-pyramid boundary. `crates/tdu-formats::geometry_3dg` resolves the same 64-bit object hash through GEOA/HASH to the matching GEOM + adjacent PT_HMap primitive and its file-relative f32 height stream. `crates/tdu-formats::material_2dm` decodes the terrain parameter, ordered LAYA layers and per-layer 2DB hash references.

The semantic link was independently checked across all 2,957 Hawaii render sets with 0 failures. Every set has exactly one common 3DD-object / 3DG-geometry hash and a 66,049-vertex (257 x 257) height grid with one position stream. The observed hierarchy is:

- 1 global `Hawai.bnk` grid: 16 x 16 tiles, 16 quads/tile, quad size 384;
- 99 area grids: same 257 x 257 vertex topology, quad size 24;
- 2,857 sector grids: same 257 x 257 vertex topology, quad size 3, yielding 768 x 768 world units.

The 2DM terrain contract was also checked across all 2,957 render sets with 0 failures. The 100 global/area-like sets have two terrain layers. The 2,857 sector sets have five terrain layers. The sector-layer roles are now confirmed against OpenTDU's retail-path reconstruction: layer 0 is the clamped ground-colour map, layer 1 the clamped ground shade/AO map, layer 2 a wrapped detail map, layer 3 the clamped ground-type map, and layer 4 a second wrapped detail map. `Material::bindTerrainParameter` binds the five layers as Clamp, Clamp, Wrap, Clamp, Wrap and uploads the terrain constants `257, 256, 96, 0`.

The two wrapped detail textures are not sector-local. Sector material hashes resolve through the `CommonWorld.bnk` ground bitmap collection (BNK group 13). A full scan of all 2,857 sector banks found four external ground hashes and 0 unresolved references: `HERB_01`, `SOL_01`, `BETON_01`, and `WATER_01`. For the representative `Sector-4-3-0-0.bnk`, the two wrapped layers use `HERB_01` and `SOL_01`, both 1024x1024. The three sector-local 1024x1024 maps are ground colour, shade/AO, and ground type.

`crates/tdu-assets::terrain::SectorTerrain` is the semantic owner that assembles BNK + 3DD + 3DG + 2DM + local 2DB + CommonWorld ground textures. It exposes typed layer roles and texture locations, preserves raw terrain custom flags and per-layer blend-mode fields, and fails closed when a referenced ground texture remains unresolved after a ground bank is supplied.

The canonical view-independent material core remains SectorTerrain::sample_material_color: sample base colour and shade at clamped sector UV; use the shade map red channel as a multiplier; sample the two detail textures with wrapped UV repeated 96 times across the sector; blend detail 0 to detail 1 by the ground-type map red channel; multiply the resulting detail into the shaded base colour.

The recovered view-dependent terrain path is now owned by TerrainShaderState plus SectorTerrain::sample_retail_material_color. Retail terrain shader bytecode confirms that HEIGHTMAPCOLOR.rgb multiplies the terrain result, HEIGHTMAPCONTRAST adds a near-camera shade lift contrast * max(1 - distance / 768, 0), and that shade term is capped at 1. Linear fog uses max(clamp((fog_end - distance) / (fog_end - fog_start), 0, 1), 1 - FOGMAX), then the pixel shader blends toward FOGCOLOR. The viewer initializes this state from the local Weather.ini DEFAULT preset: colour [1.0, 1.01954, 1.01961], contrast 0.00228, fog 24..1228, FOGMAX 0.5, fog colour [0.67156, 0.77696, 0.84926].

`tdu-viewer` consumes that canonical assembly. Its `World` view renders a demand-selected hex neighbourhood using `tdu-assets::world::HawaiiSectorCell::neighborhood(radius)`: radius 0 focuses one sector, radius 1 the verified six-neighbour ring, and radius 2 the 19-cell hex neighbourhood, preserving area-boundary wrapping and staggered-row identity. Automatic selection uses radius 0 only below camera distance 64 with sufficient edge margin for the camera/FOV footprint, radius 1 at distance 64 or near an edge, and radius 2 at distance 512. One asynchronous worker loads sectors at a time; camera target changes coalesce to the latest demand, stale results cannot replace it, overlapping decoded sectors are reused and outside sectors/templates are evicted. Forced reload bypasses the old model/sector cache; GPU texture identity includes exact content and dimensions as well as native hash, view colour space and sampler. Dragging the terrain moves the same camera-stream position.

The terrain viewport itself now runs through eframe's wgpu backend. Sampled 257 x 257 height grids are converted to indexed triangle lists and submitted through a custom `egui-wgpu` callback with a 24-bit hardware depth buffer. The previous egui `convex_polygon` painter and per-quad depth sorting were removed from the terrain path because near-edge-on projected quads could produce long filled spike artifacts. Sector terrain now uploads the five canonical 2DB bindings and evaluates the same recovered material core per fragment in WGSL: clamped ground colour/shadow/ground-type maps, the two wrapped detail maps at 96 repeats per sector, near-distance shade lift, HEIGHTMAPCOLOR and fog. `SectorTerrain::sample_retail_material_color` remains the canonical CPU reference/fallback rather than a second material definition. 2DB sRGB versus linear view-format semantics are preserved into GPU uploads, so the GPU format follows the file contract instead of forcing every decoded texture through sRGB sampling.

A real-data seam probe around area 4 / sector row 2 confirmed 1,030 shared boundary vertices across all six immediate neighbours with 0 height mismatches (257 vertices on east/west seams and 129 on each diagonal half-edge seam). Camera orientation follows the recovered TDU convention: +Y is up, yaw 0 looks toward -Z, positive yaw turns toward +X, and positive pitch looks upward. The viewer now uses a perspective orbit camera around the streamed X/Z terrain target: left drag pans the target, right drag changes yaw/pitch, wheel input changes camera distance, and vertical FOV is configurable. OpenTDU's free camera remains the reference for a later retail-style free-fly control mode.

## Canonical world overlays

`crates/tdu-formats::pmi` now owns the validated `.PMI` placement-stream contract used by the sector group-5 streams. It confirms retail version 6 / `.PMI`, the 0x1d0-byte header, 0x20-byte type header, aligned instance stride, 64-bit template hash, packed XYZ position, XYZ scale, XYZ rotation and tile index. `tdu-assets::world_scene` applies the retail sector world origin and classifies the confirmed sector streams: subtype 0x0e static props, subtype 0x0a impostor/vegetation instances and subtype 0x0d dynamic instances. Impostor/dynamic kinds 0 and 2 are excluded from the render-candidate view exactly as OpenTDU's recovered `BuildImpostorGrid` does; static PMI placement remains unfiltered like retail `InstanciatePMI`.

`crates/tdu-formats::road_sr20` owns the validated SR20 road-corridor stream used by group 5 / subtype 5. The parser validates record magic, per-record count, relative non-overlapping height/lateral arrays, `ER20` footer and in-bounds 16-byte record alignment. Across the 34,336 local retail records the first height sample begins no earlier than 0x120 (not 0x124), the lateral array no earlier than 0x138, and no overlap/alignment overrun was observed. `tdu-assets::world_scene` forms 10-step cubic-Bezier corridor strips matching the recovered physics path; SR20 control points are already absolute world coordinates, not sector-relative.

`crates/tdu-formats::road_patch` owns the retail road-detail/decal stream for group 5 / subtype 0x19: version 1.1, `SPRP`/`ROPA` magic, 0x30-byte header, 0x50-byte items, four float3 corners, atlas index and bucket. `tdu-assets::world_scene` expands each item using the recovered 11-entry UV atlas and sector origin; across 1,156 streams / 84,350 items the maximum atlas index is 10 and none exceed the table, so unsupported indices are rejected rather than substituting atlas zero. Global resources come from `game/Euro/Bnk/Details/RoadPatch.bnk` (group 20 material/2DB entries). The selected retail test resolves the sRGB `COLOR` atlas as 1024x512 and area 3,2 / sector 5,7 yields 90 patch items / 360 vertices / 540 indices. These are RoadPatch decals/details, not the main pavement surface.

The main visible road surface is part of the ordinary sector group-5 3DD/3DG/2DM render set. Retail `sector_manager.cpp` instantiates every non-heightmap 3DD instance with its serialized matrix and then adds the sector world origin to matrix translation. `WorldModelSet::scene_instance_meshes` owns that transform contract. Road materials use parameter hash `0xc8ad93c95455291b`, which retail `Material::getOTForParameter` maps to render bucket 10 / ROAD. Real sectors show this is a multi-texture road shader: COLOR, MARKS, DETAIL, GLOSS and SHADOW, with 2-4 UV maps depending on the permutation. The second role is confirmed by texture-type hash `0x000000534b52414d`, little-endian `MARKS`; representative `R_M_00` is therefore a road-markings stage, not a generic blend mask. A complete Hawaii ROAD-material inventory found 4,650 ROAD materials in 1,239 sectors and nine DETAIL hashes rather than one global pavement texture. The dominant variants are `R5_D_00` (2,349 materials), `R4_D_01` (481), `R4_D_00` (445), plus `R4_D_T`, `R4_D_02` and three resolved hashed BC1 variants; `SOL_01` appears in 12 ROAD materials but its texture payload is unresolved by the current texture maps. A full geometry/material correlation scan found 54 ROAD signatures and proves DETAIL identity is not a pavement semantic: the dominant `R5_D_00` signature without custom flag 5 is 98.4% upward-facing by area, but the same `R5_D_00` with custom flag 5 set is about 39.2% up / 41.3% down / 19.5% side. Likewise one `R4_D_00` flag-5 signature is about 41.4% up / 42.9% down / 15.8% side, `R4_D_T` is about 72.3% down / 27.7% side, and `R4_D_02` observed signatures are side/down dominated. This matches in-game validation where the broad checkerboard proof changed highway curbs and suspended-road undersides as well as pavement. Custom flag 5 is only an observed correlation, not yet a named retail semantic. Rendering only the first COLOR stage caused the visibly smeared pavement. The canonical first visible-road fallback selects the DETAIL stage and the final declared UV map for this road parameter, while CommonWorld provides the external texture payload. In area 3,2 / sector 6,7 that is DETAIL hash `0x0030305f445f3552` on UV set 2 for the 228-vertex / 648-index direct road model. A real-data UV continuity probe found these DETAIL coordinates are road-local/path-oriented: U repeatedly uses narrow atlas bands while V measures distance along strips and often restarts between road meshes/sectors. They are therefore appropriate for repeating microdetail but are not a stable absolute-world coordinate system for seeded macro dirt/cracks. Full COLOR/MARKS/DETAIL/GLOSS/SHADOW composition and a world-position-aware road overlay remain future road-shader fidelity work. Group-5 subtype 4 and subtype 0x1b streams begin with Havok packfile data and expose Havok physics class tables; they are collision/physics resources, not visual pavement.

Tall-grass placement is driven by the sector ground-type map rather than guessed biome/object IDs. Retail `SampleGroundType` accepts a texel only when green > 0x95 and uses the blue byte as type; the grass atlas variant is 0/1/2 for type <0x40 / <0x80 / otherwise. The viewer now uses this recovered gate plus the native `game/Euro/Bnk/FX/setgrass.2DB` atlas and terrain height sampling for a close-up camera-facing grass slice. Native texture/variant/size/alpha semantics are recovered, but exact retail random distribution, multi-distance block grids, wind animation and SETBUSH far-detail path remain future fidelity work.

A complete local Hawaii scan validated the PMI/SR20 contracts across all 2,857 sector banks with 0 parser failures: 16,625 static placements, 4,386,310 impostor/vegetation placements, 203,264 dynamic placements, and 34,336 SR20 road records in 1,233 sectors. The generated SR20 mesh totals 3,194,081 vertices and 15,362,100 indices across the island. The densest sector contains 3,992 PMI placements.

The non-heightmap render chain now carries the recovered object-material contract end to end for the CommonWorld/sector instance collections. `crates/tdu-formats::scene_3dd` decodes `OBJ.` definitions, `INS.` definitions, their instance matrices, up to four LOD hash references, and each instance's ordered `MBNK` material hashes. `crates/tdu-formats::geometry_3dg` resolves the matching geometry hash, reconstructs indexed triangle-list/strip/fan meshes from real `DXVB`/`DXIB` (or legacy `DLST`) buffers, and records each primitive's `MaterialID`, supported UV sets (f32, signed-normalized 16-bit, and half-float), and f32 NORMAL data used by retail billboard foliage. `crates/tdu-formats::material_2dm::ObjectMaterialBank2Dm` resolves generic material hashes through `MAT.` -> `PAR.` -> `LAY.` to the selected UV map, texture hash, sampler-address bytes and alpha-test/reference state. `tdu-assets::world_scene::WorldModelSet` owns the semantic join `PMI template_hash -> 3DD instance -> first non-null LOD object -> 3DG mesh`, keeps PMI template geometry in object-local 3DG space, maps primitive material IDs through the instance `MBNK`, and decodes the referenced 2DB base mip for viewer use. This matches retail `BuildImpostorGrid`: instantiation starts from the serialized `InstanceEntry` but then replaces its model matrix with the PMI Scale*RotX*RotZ*RotY placement matrix, so applying the serialized 3DD instance matrix again in the viewer is incorrect.

The local CommonWorld plus all 2,857 sector banks expose 9,806 group-5/14 non-heightmap PRIM sections with zero native minimum vertex index and no malformed section traversal. The decoded triangle mesh path therefore supports this observed zero-based stream contract, rejects out-of-range indices and explicitly skips nonzero native minima until their exact stream rebasing is recovered; do not silently reinterpret them as local indices.
A complete Hawaii scan before material binding found 650 unique render-candidate impostor/dynamic template hashes. 640 resolve through the CommonWorld/sector 3DD->3DG chain, producing 451,275 unique model vertices and 909,351 indices with zero skipped primitives; 10 template hashes remain unresolved. The World Viewer caches those template meshes during asynchronous sector streaming. Resolved primitives with a material, requested UV set and decoded texture now render through the textured wgpu object pipeline; a primitive whose material/UV/texture binding cannot be resolved falls back to the previous flat-coloured mesh path. Unresolved model hashes still fall back to the debug placement marker. Static subtype-0x0e PMI remains a debug-marker path because retail `InstanciatePMI` resolves those through the separate scenaric/actor template system rather than the CommonWorld instance collection.

SR20 corridors remain dark depth-tested world surfaces. The first object-material rendering slice uploads decoded 2DB base mips, uses the recovered per-primitive UV set and wrap/clamp sampler address, and applies recovered retail alpha-test semantics in the textured wgpu shader: AlphaTest 0 enables a Greater-than-AlphaRef cutout and AlphaTest 1 disables the test. Opaque object materials use a non-blended depth-writing pipeline; blended materials use a separate non-depth-writing pipeline; textured batches are ordered deterministically to avoid frame-to-frame overlap flicker. A repeatable ignored real-data test against retail CommonWorld resolves 689 model instances with 2,139 material-bound/textured primitives, 57 recovered billboard primitives, and 295 distinct decoded texture hashes; a second probe across the first 32 sector-local render sets resolves 39 models with 88 textured primitives. Degenerate foliage quads are encoded as repeated anchor positions plus NORMAL.xy half-width/half-height offsets; the viewer expands those offsets in camera-right/world-up space before projection, matching the recovered retail billboard convention. It does not yet claim complete retail generic-material shading: multi-texture roles (normal/gloss/reflection/etc.), exact sampler filtering/mip use, blend/cull-state fidelity, lighting, camera-dependent retail LOD selection and GPU instancing remain later work.

## Still unresolved

The following are not yet canonical and require further investigation/validation before implementation claims can rely on them:

- the separate static scenaric/actor template path used by subtype-0x0e PMI;
- the 10 render-candidate impostor/dynamic template hashes that do not resolve through the current CommonWorld/sector instance collections;
- exact generic-object material shader semantics beyond the first texture/UV path, including multi-texture roles, sampler filtering/mips, blend/cull-state fidelity, lighting, retail LOD selection and GPU instancing;
- road fidelity beyond the direct sector 3DD/3DG/2DM pavement plus subtype-0x19 RoadPatch detail slice, including subtype-0x18 RoadPatch props and exact World/Road shader semantics;
- exact runtime treatment of the raw terrain blend-mode/custom-flag fields beyond the recovered five-layer shader core;
- exact retail free-fly camera movement/camera-position semantics and active time-of-day/weather interpolation beyond the recovered DEFAULT shader state;
- remaining group-5 streams such as electrical, spots, collision and other environment systems not yet needed by the current visible-world slices.

Do not build biome/environment assignment on guessed object IDs. The confirmed area/sector coordinate identity is safe to use for world navigation, but object-level identity must be recovered from real parsed resources first.