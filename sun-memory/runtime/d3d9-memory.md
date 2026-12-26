---
description: Confirmed TDU 1.66A Direct3D9 texture allocation, address-space, large-texture, and cross-process sharing findings on the current Windows 11 machine.
---

# D3D9 texture memory findings

## Original executable
The tested executable is `game/TestDriveUnlimited.exe` version MC 1.66A.

PE inspection confirms:
- x86 / PE32 (`Machine=0x014C`, optional-header magic `0x010B`);
- PE characteristics `0x010F`;
- `IMAGE_FILE_LARGE_ADDRESS_AWARE` is **not** set.

The executable imports standard `d3d9.dll` `Direct3DCreate9` and `D3DPERF_SetOptions`. It does not import `Direct3DCreate9Ex`. No D3DX texture-loader imports were found in the executable.

The 32-bit Windows 11 system D3D9 DLL does export both `Direct3DCreate9` and `Direct3DCreate9Ex`, so D3D9Ex exists on the host but TDU does not currently request it.

## Live TDU device observation
A temporary x86 `d3d9.dll` proxy was used only for instrumentation and removed after the test.

In the working `-w` launch path, TDU requested a standard D3D9 device with:
- windowed = 1;
- backbuffer = 1280x720;
- format = 22;
- refresh = 0;
- presentation interval = `0x80000000`.

This independently confirms that the current borderless launcher only stretches a 1280x720 D3D backbuffer; it does not change the render resolution.

A real TDU texture creation observed after startup was:
- 256x256;
- 1 mip level;
- usage 0;
- format 26;
- pool 1 (`D3DPOOL_MANAGED`);
- no shared-handle pointer.

This single observation does not prove every TDU texture uses MANAGED, but it proves the production path uses MANAGED for at least some textures.

## Managed-texture memory cost inside the real TDU device
Controlled DXT5 textures with a full mip chain were created on TDU's own live D3D9 device, touched through `LockRect`, measured, then released.

Measured process-private-memory deltas:
- 1024x1024: 1,400,832 bytes;
- 2048x2048: 5,611,520 bytes;
- 4096x4096: 22,421,504 bytes;
- 8192x8192: 89,665,536 bytes.

All creations and locks succeeded. The four textures retained together increased private memory by 119,099,392 bytes. After release, private memory returned to within about 20-40 KiB of the pre-test baseline.

These deltas closely match the compressed DXT5 full-mip-chain size, confirming that `D3DPOOL_MANAGED` consumes 32-bit process private address space for approximately the complete compressed texture chain.

## DEFAULT vs MANAGED process-memory comparison
A standalone x86 D3D9 probe held four 8192x8192 DXT5 full-mip-chain textures for measurement.

Baseline:
- private = 31.41 MiB;
- virtual = 389.07 MiB.

Four textures in pool 0 (`D3DPOOL_DEFAULT`):
- private = 31.45 MiB;
- virtual = 389.04 MiB.

Four textures in pool 1 (`D3DPOOL_MANAGED`):
- private = 373.46 MiB;
- virtual = 730.64 MiB.

Therefore DEFAULT did not materially consume process private/virtual memory merely by retaining these texture objects, while MANAGED added about 342 MiB, approximately the expected four compressed full mip chains. DEFAULT resources still consume GPU/driver resources when actually made resident/used; this test only establishes the 32-bit process-memory behavior.

## Large texture acceptance
On this machine, standard D3D9 `CreateTexture` accepted full-mip-chain DXT5 textures in both DEFAULT and MANAGED pools at:
- 2048x2048;
- 4096x4096;
- 8192x8192;
- 16384x16384.

This proves the current driver/device path can create textures at least up to 16384x16384. It does not by itself prove every TDU asset format, material path, BNK path, or shader accepts 16K assets.

## Shared GPU texture test
On an ordinary `IDirect3DDevice9`, a 1024x1024 DEFAULT-pool DXT5 texture creation with a non-null shared-handle pointer failed with HRESULT `0x8876086C` and returned a null handle.

Therefore the current standard-D3D9 TDU device cannot simply use the D3D9Ex shared-resource path. Cross-process GPU texture hosting would require a renderer/proxy change such as moving the relevant device/resource path to D3D9Ex or another interop design.

## Observed TDU process memory
Memory depends on startup duration and current game state. Two observed working `-w` runs were:
- about 369 MiB private / 795 MiB virtual after ~15 seconds in one run;
- about 552 MiB private / 976 MiB virtual after a longer probe run.

Treat these as observations, not fixed baselines. Combined with the original EXE lacking Large Address Aware, they make process address-space pressure a concrete concern for large MANAGED texture packs.

## Large Address Aware validation
A standalone x86 D3D9 probe was used to isolate the PE Large Address Aware bit while holding 8192x8192 DXT5 full-mip-chain MANAGED textures.

The normal Rust-built probe had characteristics `0x0122` and all 40 requested 8192x8192 MANAGED textures succeeded. A temporary copy with the LAA bit cleared had characteristics `0x0102`: 18 textures succeeded and the 19th failed with `0x8007000E`.

A temporary copy of the actual TDU executable was patched from `0x010F` to `0x012F`. It launched with `-w`, remained responsive, showed the normal game window, and created the same 1280x720 D3D9 device successfully. The temporary copy was removed after the test.

## DEFAULT upload-path tests on the real TDU device
A 4096x4096 single-level DXT5 upload path was tested on TDU's own live D3D9 device.

Confirmed:
- SYSTEMMEM source creation and LockRect/fill succeeded;
- DEFAULT destination creation succeeded;
- directly locking a normal DEFAULT destination failed with `0x8876086C`;
- `UpdateTexture` from SYSTEMMEM to DEFAULT succeeded.

A DYNAMIC + DEFAULT 4096x4096 DXT5 texture also succeeded and LockRect with DISCARD succeeded, but it increased process private memory by about 16.8 MiB.

Static DEFAULT destinations were retained after SYSTEMMEM upload. On the first device, additional retained 4096x4096 destinations increased private memory approximately linearly: two retained added 16,777,216 bytes, three added 33,562,624 bytes, and four added 50,483,200 bytes. Releasing the resources did not immediately return that cached private allocation. A second device largely reused the already-reserved driver memory.

Therefore merely creating unused DEFAULT textures is cheap, but populated DEFAULT textures can still cause the AMD D3D9 path to reserve private process memory roughly proportional to texture data. An external 64-bit asset process can remove parsing, decoding, and cache pressure from TDU, but cannot guarantee zero 32-bit address-space cost for final rendered textures.

## Production texture observation status
The proxy now has optional SetTexture/bound-texture instrumentation. Unattended/title-screen tests, including one activated-window run with a single Enter key, still showed only the previously observed 256x256 MANAGED CreateTexture call and no bound-texture events. World and vehicle texture allocation policy therefore remains unconfirmed until a probe is run during actual gameplay/world loading.

## First in-game road DETAIL proof

The first opt-in runtime hook is now implemented in `crates/suntdu-runtime`. For the local retail 1.66A executable, `Render2DB::CreateAndUploadTexture` is confirmed at VA `0x00512980` / RVA `0x00112980`; its first five bytes are `56 8B 74 24 08`. Launchers and runtime verify the exact supported image, native base and readable instruction anchors, validate the prologue, build a trampoline and check readback, protection restoration and instruction-cache flush. Unsafe native installation failure stops the opt-in path; a successful static/synthetic validation is not fresh retail gameplay evidence.

With `SUNTDU_ROAD_DETAIL_PROOF=1`, the hook overwrites recognized native ROAD DETAIL BC1 payloads with an obvious orange/blue checkerboard across the complete declared mip chain before calling the original TDU upload function. The first proof only watched `R5_D_00`; real in-world validation showed ordinary roads changed but highway sections did not. A complete scan of all 2,857 Hawaii sector banks then found 4,650 ROAD materials in 1,239 sectors and nine distinct DETAIL hashes. Resolved variants are `R4_D_T` 1024x1024, `R4_D_00` 2048x1024, `R5_D_00` 2048x1024, `R4_D_01` 1024x1024, `R4_D_02` 1024x1024, plus three hashed BC1 variants at 256x256 / 256x128 / 256x256. The ninth hash decodes to `SOL_01` but its 2DB payload was not resolved by the current CommonWorld/sector texture maps, so the proof deliberately does not patch it.

The runtime proof now recognizes all eight resolved ROAD DETAIL hashes rather than stopping after the first successful texture. For each hash it validates the authored dimensions and permits only equal power-of-two downscales on both axes, matching TDU's observed texture-quality behavior. The authored `R5_D_00` is 2048x1024, while the real game uploaded it as 1024x512, 8 mips, flags `0x84`, sRGB-DXT1 (format 51). Why the current retail runtime selects the half-resolution form is not yet proven. The proof allocates no additional road texture and leaves native material/resource lifetime unchanged; this remains a binding/upload proof, not the final generated-road architecture.

The broad proof is intentionally unsuitable as a production replacement policy. User validation confirmed it also recolors highway curbs and the underside of suspended roads. A full retail geometry/material scan explains why: some ROAD signatures using `R5_D_00`/`R4_D_00` contain large upward, downward and side-facing area under the same material family, while `R4_D_T` is predominantly downward/side-facing. Therefore final runtime ownership must move from global texture-hash mutation to semantic road shading/binding. The custom ROAD shader should preserve native DETAIL on non-pavement fragments and apply generated asphalt only to confirmed pavement; world-space macro layers can share the same surface gate. Normal orientation is a strong confirmed geometric discriminator for underside/vertical faces, but it is not by itself sufficient to classify horizontal curb tops, so the remaining retail material/UV semantics must be recovered before calling the classifier complete.

`crates/suntdu-d3d9-probe` calls `suntdu_runtime::install()` from exported `Direct3DCreate9`, so the development proxy is only the bootstrap loader. `Start SunTDU - Road Proof.ps1` builds the i686 proxy, exclusively creates and verifies ownership of its temporary `game/d3d9.dll`, refuses pre-existing game/proxy state, applies the borderless helper only to its owned child, restores environment variables and removes only its verified proxy after game exit. A failed cleanup or nonzero game exit is not a successful proof. `Start SunTDU - Road Proof.cmd` is the double-click wrapper.

An earlier automated startup smoke with the proxy enabled confirmed module base `0x00400000`, hook target `0x00512980`, trampoline installation, protection restoration, instruction-cache flush and the game still alive after eight seconds. A later proof-launch smoke confirmed the 1280x720 windowed request was overridden to 1920x1080; both observed device creations succeeded. Startup alone did not upload `R5_D_00`; subsequent user in-world validation confirmed the global checker behavior described above. The temporary proxy was removed after each smoke. The hardened launch/install lifecycle and log-only Road Zone Observe stage still require fresh interactive retail validation. Mapped writable pages and a legal mip chain do not independently prove native BMAP allocation extent.

Do not use OpenTDU's `FUN_009a6d50` comment as a retail `SectorBank::instanciate` hook address: disassembly of the local executable at `0x009A6D50` is a different routine. The local `0x00705CB0` disassembly is consistent with recovered `Sector::reset` behavior (including road-patch teardown), but the sector-instantiation hook address/signature must be recovered independently before the runtime moves from the global DETAIL proof to sector-local bindings.

## Retail Sandbox world-view bootstrap

The viewer's Retail Engine path reuses the existing i686 `suntdu-d3d9-probe` as the loader rather than launching an uninstrumented retail game. `Start TDU` builds the proxy, refuses to overwrite a pre-existing `game/d3d9.dll`, installs it temporarily, sets `SUNTDU_RETAIL_WORLD_VIEWER=1`, and removes only the proxy file it installed after its owned child exits.

For local retail 1.66A, disassembly confirms the `TestDriveGameInstance` global pointer at VA `0x010E7238` / RVA `0x00CE7238`. The retail constructor stores `wishedGameMode` at +0xE8, `activeGameMode` at +0x100, `previousGameMode` at +0x104, and the game-mode pending flags byte at +0x108. `GM_Sandbox` is mode 12. A first implementation set those fields from `Direct3DCreate9`; although the runtime initially logged `wished=0->12 active=0->12`, a second controlled smoke read the live process ten seconds later and found `wished=12 active=24 previous=18`, proving the normal VideoBumper/Login startup path subsequently overrode the active mode.

The production bootstrap therefore establishes the mode before that startup path. Retail `TestDriveGameInstance::initialize` is confirmed at VA `0x0097C8F0` / RVA `0x0057C8F0`, with first bytes `A0 E4 05 14 01` loading the main-menu flag before `test al, al`. When and only when `SUNTDU_RETAIL_WORLD_VIEWER=1`, the x86 proxy DLL process-attach entry point validates those exact bytes and changes them to `31 C0 90 90 90` (`xor eax,eax; nop; nop; nop`). This makes retail take its existing no-main-menu branch; the later `Direct3DCreate9` runtime install independently verifies that the early patch is present and then writes wished/active Sandbox, records previous active mode, and clears the pending byte. The road proof remains independently feature-gated and is not installed by Retail World Viewer alone.

A controlled smoke using the actual retail executable and temporary proxy logged `RETAIL_WORLD_EARLY_PATCH target=0x97c8f0 bytes=[31, C0, 90, 90, 90]`, then `RETAIL_WORLD_FORCED ... wished=0->12 active=0->12 previous=-1 pending=0->0`. After ten seconds the owned process was still alive and direct `ReadProcessMemory` reported `wished=12 active=12 previous=0`; cleanup then removed `game/d3d9.dll`.

Retail Sandbox's developer Flash overlay is now bypassed at its semantic owner rather than hidden in the viewer. Local retail disassembly confirms `GMSandbox::reset` at VA `0x00727000`; its only code xref to the literal `SANDBOX` starts at VA `0x00727013` / RVA `0x00327013`, where it resolves the Flash player and stores it at the Sandbox object's +`0x103220` field. The runtime validates the exact 13-byte sequence `68 18 B2 F0 00 8D 44 24 20 50 8D 4C 24` and replaces it with `xor eax,eax; mov [esi+0x103220],eax; jmp 0x0072706F`. This skips only the Sandbox Flash-player lookup while preserving the native streaming/camera setup that follows. The patch is fail-closed and logs `RETAIL_WORLD_FLASH_BYPASS`. User-side validation confirmed that the patched Sandbox renders the clean retail world without the developer Flash overlay, and later validation confirmed the readiness-gated focus handoff plus native camera/streaming bridge.

OpenTDU source is only the semantic reference for what retail Sandbox owns: its recovered `GMSandbox::reset` seeds the overlook camera and points world streaming at that chase-camera position. OpenTDU's later `gbEnableWorldViewer`/debug `toggleFreeCam` additions are not treated as retail addresses. SunTDU now drives the retail camera explicitly through the shared typed `RetailCameraControl` contract rather than assuming those debug-only additions exist in the original executable. The camera control file is now 52 bytes: a 48-byte sequence-stamped command record followed by a 4-byte runtime status word at offset 48, with the path passed through `SUNTDU_RETAIL_CAMERA_CONTROL`. A first D3D9 Present-vtable bridge proved to be the wrong lifecycle point: live user validation changed viewer-side coordinates but not the rendered image, and the runtime log contained no `RETAIL_CAMERA_CONTROL`, showing that this retail path did not traverse the patched device Present entry. That proxy Present hook was removed. The runtime now validates the exact retail call bytes `E8 C0 5B 03 00` at VA `0x008ADF4B` / RVA `0x004ADF4B` and redirects only that call through its bridge before invoking the untouched `GSCamera::bindToRender` at VA `0x008E3B10` / RVA `0x004E3B10`. The caller has just copied `pActiveVehicleCamera` into inline `defaultCamera`; the bridge writes the confirmed CameraGame fields (world position +256, world target +272, local position +288, local target +304, up +320) to both `pActiveVehicleCamera` at GSCamera +512 and `defaultCamera` at GSCamera +144. Native `bindToRender` then copies that controlled default into its render camera and rebuilds the matrices, while Sandbox streaming still follows the active camera position. The runtime now publishes `STATUS_RENDER_READY` only after 120 successful native camera-bind frames; the viewer waits for that acknowledgment and then keeps TDU foreground for an additional 3 seconds before returning focus, avoiding the earlier fixed 300 ms handoff while the retail window was still black. A controlled fresh-process camera smoke then changed the control X coordinate from 43311 to 43411 and direct readback confirmed `pActiveVehicleCamera`, inline `defaultCamera`, and inline render `activeCamera` all held X=43411 after native bind; the runtime also logged `RETAIL_CAMERA_BIND_BRIDGE`, `RETAIL_CAMERA_CONTROL`, and `RETAIL_CAMERA_RENDER_READY frames=120`. Because Sandbox already points retail world streaming at the chase-camera world-position storage, this keeps the canonical streaming owner tied to the same camera state instead of introducing a second streaming authority. User-side validation confirmed both native camera motion and object streaming. A low-altitude run later crashed retail with 0xc0000005, and a controlled Y=-50 camera command reproduced the same exit code. Retail `FUN_00843dd0` was recovered as the native heightmap sampler and its call ABI was identified, but calling it directly from the camera-bind hook crashed on the first probe, so that in-process approach was rejected and reverted. Ground protection belongs in the 64-bit viewer instead: use the canonical `HawaiiSectorCell` mapping plus parsed `SectorTerrain::sample_height_uv`, then publish only a position clamped at least 1.5 m above terrain. The viewer maps RMB-drag and W/S/A/D/Q/E/Shift to absolute camera state; direct FOV application remains later work.

## Design implication
For high-resolution texture work:
1. LAA is validated for startup and materially raises the 32-bit texture allocation ceiling.
2. Keep decoding, BNK work, procedural generation/composition, BC transcoding, metadata and large caches in a 64-bit asset process.
3. The 32-bit runtime should receive final GPU-ready mip payloads, create only the active D3D9 working set, prefetch nearby sectors and evict on sector reset/unload.
4. Use staged SYSTEMMEM -> DEFAULT uploads selectively while measuring driver-side private-memory caching; standard-D3D9 shared GPU handles are not a viable primary cross-process transport on the tested device.
5. Revisit deeper renderer/device changes only if LAA plus bounded streaming and eviction are insufficient.

## Spatial road material observation (retail static evidence, dynamic proof pending)

The semantic owner is the native road material/geometry path, not the shared DETAIL texture hash. OpenTDU's `SectorBank::instanciate` / material reference model demonstrates the design but is not the address contract of the retail game. In the local executable SHA-256 `1408778de813902587ad83438bce52a606f8895c5d74478762ad1c9cf92d5a96` (base `0x00400000`), the validated road material relocation call at `0x006FF966` targets `0x006FE120`. The enclosing path at `0x006FF851..0x006FF88E` stores absolute integer X/Z minus stream origin, selected through `0x00FA496C` with vectors at `0x00FAC250` or `0x00FA49A0`. The relocated material table at geometry+0x1a50 has MATA/HASH entries with hash and relocated MAT pointer; generic PAR type 2 and `ROAD_PARAMETER_HASH` identify the semantic material, LAY entries carry requested bitmap and relocated section pointers. The actual material bind call at `0x0060237B` targets `0x00601F90`; reset at `0x00705CB0` contains the object-render-set teardown with owner+0x7d0. These are static disassembly facts, not installed function hooks or fully recovered lifetime contracts.

The native indexed-draw wrapper at `0x005FE0C0` calls `IDirect3DDevice9::DrawIndexedPrimitive` via slot 82 at `0x005FE162`, returning to `0x005FE168`; ESI contains the PRIM payload, native vertex offset/count and index offset at +32/+36/+40, and the type-4 strip count is index count minus two. The actual D3D draw has base vertex 0. The render context (`0x00F47220`, active MAT +0x1c), scene (`0x00FE77C0`, flags +0x24) and transform (`0x00FE77CC`, matrix+0, count+64) are diagnostic candidates to correlate with the native geometry. Absolute translation is reconstructed by adding the sampled stream origin exactly once; actual visible geometry and all pass/LOD/instance semantics still require in-game confirmation.

`Start SunTDU - Road Zone Observe.cmd` is the independent, opt-in log-only milestone: it requires the exact retail executable, builds the i686 proxy, refuses an active TDU or pre-existing proxy, launches only its own game window, preserves the global checker proof and other mode settings, and removes only its own verified temporary proxy after the game exits. The runtime checks disk SHA and loaded instruction anchors, installs one atomic data vtable slot after successful CreateDevice (not native executable CALL patches), forwards actual arguments and HRESULT, and records bounded/coherent native PRIM, role metadata, transform/stream and actual DIP evidence with explicit unknown surface, bound-resource, sector-owner and frame status. It does not recolor textures. Fresh timestamped runtime and proxy diagnostic logs are written in TEMP and previous runs are not overwritten. Unsupported provider/table/transform/material or incoherent state is not a successful candidate. Any unreconciled installation effects abort this diagnostic startup.

`tdu-assets::road_evidence` uses the canonical decoded geometry/material/world paths for host comparison, not another map or surface classifier. The actual ignored test of sectors 3-2-5-7 and 3-2-6-7 found the same ROAD material `4554414D908298A4` and DETAIL `R5_D_00`, different SHADOWs; raw type-4 strip vertex counts 1906/228 and index counts 2771/343, giving expected DIP primitive counts 2769/341. Broad orientation evidence (1142/144 upward faces and 610/72 steep) is not a sufficient pavement gate; curbs, passes, stacked roads and LOD still need confirmation. Priority sampling of those DIP range fixtures is only a diagnostic aid, not sector identity. A future host join requires actual resolved distinct metadata, matching draw subset and world evidence; visibility/simultaneity and actual sampler/role are not proved by these log lines.

Production remains contingent on the above real retail evidence. Keep host-side 64-bit generation/caching and GPU-ready full mip payloads, bounded 32-bit active textures and verified native material ownership/lifecycle. Prefer per-instance/material selective DETAIL binding at the actual draw or proven native material seam, preserve all other native roles, and use continuous absolute-world macro rather than reimplementing regional behavior in local repeat UVs. OpenTDU's `RuntimeRender2DB` is reference evidence only; exact retail creation/release and shader contracts require independent validation.

The instrumentation proxy was removed from `game/` after testing.