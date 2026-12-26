//! Opt-in observation at the actual retail indexed draw. No native code patch or texture mutation.
use super::{InstallError, platform};
use platform::memory_info;
use std::collections::HashSet;
use std::ffi::c_void;
use std::mem::{size_of, transmute};
#[cfg(test)]
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use tdu_formats::geometry_3dg::NativeDrawRange;
use tdu_formats::material_2dm::{MaterialTextureRef, ROAD_DETAIL_TEXTURE_TYPE, ROAD_PARAMETER_HASH, SHADOW_TEXTURE_TYPE};

const BASE: usize = super::RETAIL_IMAGE_BASE;
const NATIVE_DIP_RETURN: usize = 0x005f_e168;
const RENDER_CONTEXT_RVA: usize = 0x00b4_7220;
const ACTIVE_SCENE_RVA: usize = 0x00be_77c0;
const ACTIVE_TRANSFORM_RVA: usize = 0x00be_77cc;
const D3D_DEVICE_RVA: usize = 0x00ba_c528;
const DIP_SLOT: usize = 82;
const INVALID_CALL: i32 = 0x8876_086cu32 as i32;
const MAX_SECTION: usize = 32 * 1024 * 1024;
const MAX_ATTEMPTS: usize = 4096;
const MAX_EVENTS: [usize; 3] = [256, 64, 64];
const ATTEMPTS_PER_LANE: [usize; 3] = [MAX_ATTEMPTS, 512, 512];
const SAMPLE_EVERY: usize = 32;
const CAPTURE_TIME: Duration = Duration::from_secs(600);
const MIN_INTERVAL: Duration = Duration::from_millis(25);

static VERIFIED: AtomicBool = AtomicBool::new(false);
static ENABLED: AtomicBool = AtomicBool::new(false);
static VTABLE: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static CAPTURE_THREAD: AtomicUsize = AtomicUsize::new(0);
static CALLS: AtomicUsize = AtomicUsize::new(0);
static INSTALL_LOCK: Mutex<()> = Mutex::new(());
static CAPTURE: OnceLock<Mutex<Capture>> = OnceLock::new();

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentThreadId() -> u32;
}

fn report(line: &str) {
    #[cfg(not(test))]
    platform::log_line(line);
    #[cfg(test)]
    eprintln!("{line}");
}

fn verified_exe() -> bool {
    std::env::current_exe().is_ok_and(|path| super::verified_retail_executable(&path))
}
fn read<const N: usize>(address: usize) -> Option<[u8; N]> {
    platform::read_memory(address)
}

fn u32_at(address: usize) -> Option<u32> { Some(u32::from_le_bytes(read(address)?)) }
fn u64_at(address: usize) -> Option<u64> { Some(u64::from_le_bytes(read(address)?)) }
fn pointer_at(address: usize) -> Option<usize> {
    let p = u32_at(address)? as usize;
    (p != 0).then_some(p)
}
fn word(bytes: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(offset..offset.checked_add(4)?)?.try_into().ok()?))
}

#[derive(Clone, Copy)]
struct Section { address: usize, direct: usize }
impl Section {
    fn payload(self) -> usize { self.address + 16 }
}
fn section(address: usize, kind: &[u8; 4], min_payload: usize) -> Option<Section> {
    let h = read::<16>(address)?;
    let size = word(&h, 8)? as usize;
    let direct = word(&h, 12)? as usize;
    if &h[..4] != kind || direct < 16usize.checked_add(min_payload)? || direct > size
        || size > MAX_SECTION || address.checked_add(size).is_none() {
        return None;
    }
    Some(Section { address, direct })
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Role {
    layer_index: u8,
    texture: MaterialTextureRef,
    relocated_bitmap: Option<u64>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
struct RoadMaterial {
    material: usize,
    parameter: usize,
    layer: usize,
    uv_maps: u8,
    flags: [u8; 8],
    roles: Vec<Role>,
}

// MAT/PAR/LAY are independently relocated sections (not nested MAT children).
// Read only exact bounded payloads, verify kinds and pointer chain twice.
// The relocated BMAP hash is metadata, NOT evidence of D3D sampler binding.
fn read_road_material(material: usize) -> Option<RoadMaterial> {
    let mat = section(material.checked_sub(16)?, b"MAT.", 0xd4)?;
    let data = read::<0xd4>(mat.payload())?;
    if u16::from_le_bytes(data[2..4].try_into().ok()?) == 0 { return None; }
    let parameter = section(word(&data, 0xd0)? as usize, b"PAR.", 0x50)?.payload();
    let par = read::<0x50>(parameter)?;
    if word(&par, 0)? != 2 || u64::from_le_bytes(par[8..16].try_into().ok()?) != ROAD_PARAMETER_HASH {
        return None;
    }
    let layer_header = section(word(&par, 0x44)? as usize, b"LAY.", 16)?;
    let layer = layer_header.payload();
    let head = read::<16>(layer)?;
    let count = head[12] as usize;
    let needed = 32usize.checked_mul(count)?.checked_add(32)?;
    if count == 0 || count > 8 || layer_header.direct < needed { return None; }
    let mut roles = Vec::with_capacity(count);
    for i in 0..count {
        let entry = layer.checked_add(16 + i * MaterialTextureRef::ENTRY_LEN)?;
        let bytes = read::<{ MaterialTextureRef::ENTRY_LEN }>(entry)?;
        let texture = MaterialTextureRef::from_layer_entry(&bytes)?;
        let relocated_bitmap = section(word(&bytes, 16)? as usize, b"BMAP", 8)
            .and_then(|s| u64_at(s.payload()));
        roles.push(Role { layer_index: i as u8, texture, relocated_bitmap });
    }
    // Exactly one nonempty DETAIL and SHADOW role for a geographically useful candidate.
    for kind in [ROAD_DETAIL_TEXTURE_TYPE, SHADOW_TEXTURE_TYPE] {
        let mut matches = roles.iter().filter(|r| r.texture.texture_type_hash == kind);
        let role = matches.next()?;
        if matches.next().is_some() || role.texture.bitmap_hash == 0 { return None; }
    }
    Some(RoadMaterial { material, parameter, layer, uv_maps: par[0x24],
        flags: par[0x38..0x40].try_into().ok()?, roles })
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Context {
    device: usize,
    context: usize,
    material: usize,
    scene: usize,
    flags: u8,
    selector: u8,
    stream: [u32; 3],
    transform: usize,
    matrix: [u32; 16],
    transform_count: u32,
}
fn context(device: usize) -> Option<Context> {
    if pointer_at(BASE + D3D_DEVICE_RVA)? != device { return None; }
    let context = pointer_at(BASE + RENDER_CONTEXT_RVA)?;
    let material = pointer_at(context.checked_add(0x1c)?)?;
    let scene = pointer_at(BASE + ACTIVE_SCENE_RVA)?;
    let flags = read::<1>(scene.checked_add(0x24)?)?[0];
    let selector = read::<1>(BASE + platform::STREAM_ORIGIN_SELECTOR_RVA)?[0];
    let stream_ptr = BASE + if selector == 0 { platform::STREAM_ORIGIN_A_RVA }
        else { platform::STREAM_ORIGIN_B_RVA };
    let bytes = read::<12>(stream_ptr)?;
    let stream = [word(&bytes, 0)?, word(&bytes, 4)?, word(&bytes, 8)?];
    let transform = pointer_at(BASE + ACTIVE_TRANSFORM_RVA)?;
    let bytes = read::<68>(transform)?;
    let mut matrix = [0; 16];
    for (i, value) in matrix.iter_mut().enumerate() { *value = word(&bytes, i * 4)?; }
    let transform_count = word(&bytes, 64)?;
    if !stream.iter().chain(matrix.iter()).all(|&v| f32::from_bits(v).is_finite())
        || transform_count != 1 || read::<1>(BASE + platform::STREAM_ORIGIN_SELECTOR_RVA)?[0] != selector {
        return None;
    }
    Some(Context { device, context, material, scene, flags, selector, stream, transform, matrix, transform_count })
}
impl Context {
    fn absolute_translation(&self) -> Option<[f32; 3]> {
        let mut result = [0.; 3];
        for i in 0..3 {
            result[i] = f32::from_bits(self.matrix[12+i]) + f32::from_bits(self.stream[i]);
        }
        result.iter().all(|v| v.is_finite() && v.abs() < 100_000.).then_some(result)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Dip {
    kind: u32, base: i32, min: u32, vertices: u32, start: u32, primitives: u32,
}
// Verified 0x5fe0c0..0x5fe16c, type 4 -> D3D triangle strip (5),
// native helper 0x5fda50 returns index_count-2; actual base vertex 0.
fn matches_strip(raw: NativeDrawRange, dip: Dip) -> bool {
    raw.primitive_type == 4 && dip.kind == 5 && dip.base == 0 && dip.primitives > 0
        && raw.vertex_offset == dip.min && raw.vertex_count == dip.vertices
        && raw.index_offset == dip.start && raw.index_count.checked_sub(2) == Some(dip.primitives)
}
fn primitive_at(p: usize) -> Option<NativeDrawRange> {
    let section = section(p.checked_sub(16)?, b"PRIM", NativeDrawRange::PAYLOAD_LEN)?;
    NativeDrawRange::from_primitive_payload(&read::<{NativeDrawRange::PAYLOAD_LEN}>(section.payload())?)
}

#[derive(Debug)]
struct Sample {
    before: Context, primitive: usize, raw: NativeDrawRange, dip: Dip, material: RoadMaterial,
}
fn sample(device: usize, primitive: usize, dip: Dip) -> Result<Sample, &'static str> {
    let raw = primitive_at(primitive).ok_or("invalid_prim_section")?;
    if !matches_strip(raw, dip) { return Err("native_range_mismatch"); }
    let before = context(device).ok_or("unavailable_or_multi_transform")?;
    if before.absolute_translation().is_none() { return Err("invalid_absolute_translation"); }
    let material = read_road_material(before.material).ok_or("nonroad_or_incompatible_material")?;
    if context(device).as_ref() != Some(&before) || primitive_at(primitive) != Some(raw)
        || read_road_material(before.material).as_ref() != Some(&material) {
        return Err("incoherent_native_snapshot");
    }
    Ok(Sample { before, primitive, raw, dip, material })
}

struct Capture {
    start: Instant,
    last: [Option<Instant>; 3],
    attempts: [usize; 3],
    rejects: [usize; 3],
    events: [usize; 3],
    seen: HashSet<String>,
}
#[derive(Clone, Copy)]
struct Ticket { lane: usize, sequence: usize, elapsed_ms: u128 }

// Priority is a diagnostic fixture from road_evidence's actual adjacent-sector
// test, NOT a sector classifier. A/B numbers alone never establish identity.
fn lane(dip: Dip) -> usize {
    if dip.kind == 5 && dip.base == 0 && dip.min == 0 && dip.start == 0 {
        match (dip.vertices, dip.primitives) {
            (1906, 2769) => return 1,
            (228, 341) => return 2,
            _ => {}
        }
    }
    0
}
fn capture() -> &'static Mutex<Capture> {
    CAPTURE.get_or_init(|| Mutex::new(Capture {
        start: Instant::now(), last: [None; 3], attempts: [0; 3],
        rejects: [0; 3], events: [0; 3], seen: HashSet::new(),
    }))
}
fn permit_sample(dip: Dip) -> Option<Ticket> {
    if !ENABLED.load(Ordering::Acquire) { return None; }
    let sequence = CALLS.fetch_add(1, Ordering::Relaxed);
    let lane = lane(dip);
    if lane == 0 && sequence % SAMPLE_EVERY != 0 { return None; }
    let Ok(mut c) = capture().try_lock() else { return None };
    let now = Instant::now();
    let elapsed = now.duration_since(c.start);
    let exhausted = |i: usize| c.attempts[i] >= ATTEMPTS_PER_LANE[i] || c.events[i] >= MAX_EVENTS[i];
    if elapsed >= CAPTURE_TIME || (0..3).all(exhausted) {
        if ENABLED.swap(false, Ordering::AcqRel) {
            let msg = format!("ROAD_ZONE_CAPTURE_LIMIT attempts={:?} rejects={:?} unique={:?}", c.attempts, c.rejects, c.events);
            drop(c);
            report(&msg);
        }
        return None;
    }
    if exhausted(lane) || c.last[lane].is_some_and(|last| now.duration_since(last) < MIN_INTERVAL) {
        return None;
    }
    c.last[lane] = Some(now);
    c.attempts[lane] += 1;
    Some(Ticket { lane, sequence, elapsed_ms: elapsed.as_millis() })
}
fn rejected(ticket: Ticket, reason: &str) {
    let Ok(mut c) = capture().try_lock() else { return };
    c.rejects[ticket.lane] += 1;
    let n = c.rejects[ticket.lane];
    drop(c);
    if n <= 20 || n.is_power_of_two() {
        report(&format!("ROAD_ZONE_DRAW_REJECT lane={} seq={} ms={} n={n} reason={reason}", ticket.lane, ticket.sequence, ticket.elapsed_ms));
    }
}
fn finished(ticket: Ticket, sample: Sample, result: i32) {
    if result < 0 { rejected(ticket, &format!("actual_dip_failed_hr=0x{:08X}", result as u32)); return; }
    if context(sample.before.device).as_ref() != Some(&sample.before)
        || primitive_at(sample.primitive) != Some(sample.raw)
        || read_road_material(sample.before.material).as_ref() != Some(&sample.material) {
        rejected(ticket, "native_context_changed_during_forward"); return;
    }
    let key = format!("{:?}", sample);
    let Ok(mut c) = capture().try_lock() else { return };
    if c.events[ticket.lane] >= MAX_EVENTS[ticket.lane] || !c.seen.insert(key) { return; }
    c.events[ticket.lane] += 1;
    let unique = c.events[ticket.lane];
    drop(c);
    let shadow_resolved = sample.material.roles.iter().any(|r| r.texture.texture_type_hash == SHADOW_TEXTURE_TYPE && r.relocated_bitmap.is_some_and(|h| h != 0));
    report(&format!(
        "ROAD_ZONE_ACTUAL_DIP lane={} n={unique} seq={} ms={} hr=0x{:08X} caller=0x{:08X} primitive=0x{:08X} raw={:?} actual={:?} scene_flags=0x{:02X} selector={} stream={:?} matrix_bits={:?} transform_count={} absolute_translation_candidate={:?} material={:?} shadow_metadata_resolved={} native_binding=unverified surface=unverified sector_owner=unverified frame=unverified",
        ticket.lane, ticket.sequence, ticket.elapsed_ms, result as u32, NATIVE_DIP_RETURN, sample.primitive, sample.raw, sample.dip, sample.before.flags,
        sample.before.selector, sample.before.stream.map(f32::from_bits), sample.before.matrix,
        sample.before.transform_count, sample.before.absolute_translation(), sample.material, shadow_resolved));
}

type Draw = unsafe extern "system" fn(*mut c_void, u32, i32, u32, u32, u32, u32) -> i32;

// The original native call site is exactly 0x5fe162: CALL [vtable+328].
// Its ESI holds the native PRIM payload through the call (verified assembly).
// Preserve the standard COM stdcall ABI; duplicate 7 original stack arguments,
// then pass incoming ESI and return address to a stdcall helper. The original
// 7 arguments remain untouched; helper returns EAX, RET 28 consumes them.
#[unsafe(naked)]
unsafe extern "system" fn hook_dip(_: *mut c_void, _: u32, _: i32, _: u32, _: u32, _: u32, _: u32) -> i32 {
    std::arch::naked_asm!(
        "push dword ptr [esp + 28]", "push dword ptr [esp + 28]",
        "push dword ptr [esp + 28]", "push dword ptr [esp + 28]",
        "push dword ptr [esp + 28]", "push dword ptr [esp + 28]",
        "push dword ptr [esp + 28]", "push esi", "push dword ptr [esp + 32]",
        "call {helper}", "ret 28", helper = sym forward_dip,
    )
}
unsafe extern "system" fn forward_dip(caller: usize, primitive: usize, this: *mut c_void,
    kind: u32, base: i32, min: u32, vertices: u32, start: u32, primitives: u32) -> i32 {
    let original = ORIGINAL.load(Ordering::Acquire);
    if original == 0 || this.is_null() { return INVALID_CALL; }
    // A dispatch already reached this hook through the patched slot. Even if a
    // valid device's table changed meanwhile, forward the exact published method.
    // Current table and native device identity gate observation, not forwarding.
    let observed_table = unsafe { *(this.cast::<usize>()) } == VTABLE.load(Ordering::Acquire);
    let draw: Draw = unsafe { transmute(original) };
    let dip = Dip { kind, base, min, vertices, start, primitives };
    let observation = if observed_table && caller == NATIVE_DIP_RETURN && kind == 5 && base == 0
        && vertices > 0 && primitives > 0 && ENABLED.load(Ordering::Acquire) {
        let thread = unsafe { GetCurrentThreadId() } as usize;
        let assigned = CAPTURE_THREAD.compare_exchange(0, thread, Ordering::AcqRel, Ordering::Acquire)
            .unwrap_or_else(|previous| previous);
        if assigned != 0 && assigned != thread {
            None
        } else if let Some(ticket) = permit_sample(dip) {
            Some((ticket, sample(this as usize, primitive, dip)))
        } else { None }
    } else { None };
    let hr = unsafe { draw(this, kind, base, min, vertices, start, primitives) };
    if let Some((ticket, candidate)) = observation {
        match candidate { Ok(data) => finished(ticket, data, hr), Err(reason) => rejected(ticket, reason) }
    }
    hr
}

fn provider_method(address: usize, provider: usize) -> bool {
    provider != 0 && memory_info(address).is_some_and(|info| info.allocation == provider
        && matches!(info.protect & 0xff, 0x10 | 0x20 | 0x40 | 0x80))
}
fn installation_fatal(changed: bool, original_readback: bool, protection_restored: bool) -> bool {
    !protection_restored || (changed && !original_readback)
}
fn fail_unsafe_install(reason: &str) -> ! {
    ENABLED.store(false, Ordering::Release);
    report(&format!("ROAD_ZONE_HOOK_FATAL {reason}; diagnostic startup aborted (unreconciled installation)"));
    // This is an opt-in diagnostic startup, before returning the new device.
    // Never continue into gameplay with an unverified slot or page protection.
    std::process::abort()
}
fn restore_protection(slot: usize, original: u32) -> bool {
    let mut ignored = 0;
    (unsafe { platform::VirtualProtect(slot as *mut c_void, size_of::<usize>(), original, &mut ignored) != 0 })
        && memory_info(slot).is_some_and(|m| m.protect == original)
}

// Only patch one aligned data pointer, not any executable bytes. An atomic
// compare/exchange is safe for readers on this x86 ABI; publish the exact
// original before patching, preserve it even if rollback fails. Do not touch
// an unexpected or differently owned table/slot.
pub(super) unsafe fn hook_device(device: *mut c_void, provider: *mut c_void) -> Result<(), &'static str> {
    if !VERIFIED.load(Ordering::Acquire) { return Err("retail image not verified"); }
    let _guard = INSTALL_LOCK.lock().map_err(|_| "installation lock poisoned")?;
    let table = pointer_at(device as usize).ok_or("device interface unavailable")?;
    let slot = table.checked_add(DIP_SLOT * size_of::<usize>()).ok_or("slot overflow")?;
    if slot % size_of::<usize>() != 0 { return Err("unaligned DIP slot"); }
    let current = pointer_at(slot).ok_or("DIP slot unavailable")?;
    let replacement = hook_dip as *const () as usize;
    let owned_table = VTABLE.load(Ordering::Acquire);
    if owned_table != 0 {
        return if owned_table == table && current == replacement && ENABLED.load(Ordering::Acquire) {
            Ok(())
        } else { Err("different table or previous capture/installation ended") };
    }
    let info = memory_info(slot).ok_or("vtable page unavailable")?;
    if !matches!(info.protect & 0xff, 0x02 | 0x04 | 0x08) || !provider_method(current, provider as usize)
        || slot.checked_add(size_of::<usize>()).ok_or("slot overflow")? > info.base.checked_add(info.region_size).ok_or("region overflow")?
        || current == replacement {
        return Err("unexpected vtable data page or method");
    }
    let mut old = 0;
    if unsafe { platform::VirtualProtect(slot as *mut c_void, size_of::<usize>(), 0x04, &mut old) } == 0 {
        return Err("DIP slot protection change failed");
    }
    if old != info.protect {
        let restored = restore_protection(slot, old);
        if !restored { fail_unsafe_install("unexpected page protection restoration failed"); }
        return Err("page protection changed before installation");
    }
    VTABLE.store(table, Ordering::Release);
    ORIGINAL.store(current, Ordering::Release);
    let atomic = unsafe { &*(slot as *const AtomicUsize) };
    let changed = atomic.compare_exchange(current, replacement, Ordering::AcqRel, Ordering::Acquire).is_ok();
    let restored = restore_protection(slot, old);
    if !changed || !restored || pointer_at(slot) != Some(replacement) {
        let mut rollback = !changed || pointer_at(slot) == Some(current);
        if changed && pointer_at(slot) == Some(replacement) {
            let mut ignored = 0;
            if unsafe { platform::VirtualProtect(slot as *mut c_void, size_of::<usize>(), 0x04, &mut ignored) } != 0 {
                rollback = atomic.compare_exchange(replacement, current, Ordering::AcqRel, Ordering::Acquire).is_ok();
            }
        }
        let page_ok = restore_protection(slot, old);
        let bytes_ok = pointer_at(slot) == Some(current);
        report(&format!("ROAD_ZONE_HOOK_REJECT changed={changed} rollback={rollback} original_readback={bytes_ok} protection_restored={page_ok}"));
        // Preserve ORIGINAL/VTABLE for any already dispatched call. An
        // unreconciled mutation is fatal, not a harmless diagnostic rejection.
        if installation_fatal(changed, bytes_ok, page_ok) {
            fail_unsafe_install("DIP slot or page protection could not be restored");
        }
        return Err("DIP slot installation rejected; owned effects reconciled");
    }
    ENABLED.store(true, Ordering::Release);
    report("ROAD_ZONE_HOOK_INSTALLED mode=actual_dip_log_only slot=82 native_code_patches=0 texture_mutation=0");
    Ok(())
}

pub(super) fn install(module: *mut u8) -> Result<(), InstallError> {
    if module as usize != BASE || !verified_exe() {
        return Err(InstallError::RoadZoneProbeFailed("unexpected retail executable SHA256 or image base"));
    }
    // Validate actual call boundary and native context/origin anchors as well as exact disk SHA.
    if read::<6>(0x005f_e162) != Some([0xff,0x92,0x48,0x01,0x00,0x00])
        || read::<7>(0x005f_e0ca) != Some([0x56,0x8b,0x74,0x24,0x28,0x74,0x18])
        || read::<7>(0x005f_e168) != Some([0x5e,0x83,0xc4,0x20,0xc3,0xcc,0xcc])
        || read::<8>(0x0051_3970) != Some([0x8b,0x44,0x24,0x04,0x50,0x89,0x41,0x1c])
        || read::<15>(0x006f_f851) != Some([0xf3,0x0f,0x2a,0x45,0x0c,0xf3,0x0f,0x11,0x44,0x24,0x1c,0xf3,0x0f,0x5c,0x00]) {
        return Err(InstallError::RoadZoneProbeFailed("native runtime anchor mismatch"));
    }
    VERIFIED.store(true, Ordering::Release);
    report("ROAD_ZONE_IMAGE_VERIFIED sha256=1408778de813902587ad83438bce52a606f8895c5d74478762ad1c9cf92d5a96 mode=log_only");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sha256_known_vector() {
        assert_eq!(super::super::retail_image::sha256(b"abc"), Some([
            0xba,0x78,0x16,0xbf,0x8f,0x01,0xcf,0xea,0x41,0x41,0x40,0xde,0x5d,0xae,0x22,0x23,
            0xb0,0x03,0x61,0xa3,0x96,0x17,0x7a,0x9c,0xb4,0x10,0xff,0x61,0xf2,0x00,0x15,0xad,
        ]));
    }

    #[test]
    fn verified_native_strip_range_matches_exact_dip() {
        let raw = NativeDrawRange { primitive_type: 4, num_bones: 0, material_id: 0,
            index_type: 1, vertex_offset: 0, vertex_count: 1906, index_offset: 0, index_count: 2771 };
        let dip = Dip { kind: 5, base: 0, min: 0, vertices: 1906, start: 0, primitives: 2769 };
        assert!(matches_strip(raw, dip));
        assert!(!matches_strip(raw, Dip { primitives: 2771, ..dip }));
        assert!(!matches_strip(raw, Dip { start: 1, ..dip }));
        assert!(!matches_strip(raw, Dip { kind: 4, ..dip }));
        assert!(!matches_strip(raw, Dip { base: -1, ..dip }));
        assert_eq!(lane(dip), 1);
        assert_eq!(lane(Dip { vertices: 228, primitives: 341, ..dip }), 2);
        assert_eq!(lane(Dip { start: 1, ..dip }), 0);
        assert!(installation_fatal(true, false, true));
        assert!(installation_fatal(false, true, false));
        assert!(!installation_fatal(true, true, true));
        assert!(!installation_fatal(false, false, true));
    }

    static TEST_CALLS: AtomicUsize = AtomicUsize::new(0);
    unsafe extern "system" fn fake_draw(this: *mut c_void, kind: u32, base: i32,
        min: u32, vertices: u32, start: u32, primitives: u32) -> i32 {
        if !this.is_null() && (kind,base,min,vertices,start,primitives) == (5,-17,19,23,29,31) {
            TEST_CALLS.fetch_add(1, Ordering::Relaxed);
            -12345
        } else { -777 }
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn VirtualAlloc(address: *mut c_void, size: usize, allocation_type: u32, protect: u32) -> *mut c_void;
        fn VirtualFree(address: *mut c_void, size: usize, free_type: u32) -> i32;
    }

    #[test]
    fn atomic_slot_install_and_naked_stdcall_forward_actual_hresult() {
        // A synthetic COM table on a dedicated allocation, never the game or a real device.
        let page = unsafe { VirtualAlloc(ptr::null_mut(), 4096, 0x3000, 0x04) };
        assert!(!page.is_null());
        let slot = page as usize + DIP_SLOT * size_of::<usize>();
        unsafe { *(slot as *mut usize) = fake_draw as *const () as usize; }
        let mut old = 0;
        assert_ne!(unsafe { platform::VirtualProtect(page, 4096, 0x02, &mut old) }, 0);
        assert_eq!(memory_info(slot).unwrap().protect, 0x02);
        let mut object = page as usize;
        let this = (&mut object as *mut usize).cast();
        VERIFIED.store(true, Ordering::Release);
        let provider = memory_info(fake_draw as *const () as usize).unwrap().allocation as *mut c_void;
        assert!(unsafe { hook_device(this, ptr::null_mut()) }.is_err());
        assert_eq!(pointer_at(slot), Some(fake_draw as *const () as usize));
        assert_eq!(memory_info(slot).unwrap().protect, 0x02);
        unsafe { hook_device(this, provider) }.unwrap();
        assert_eq!(memory_info(slot).unwrap().protect, 0x02);
        assert_eq!(pointer_at(slot), Some(hook_dip as *const () as usize));
        let d: Draw = unsafe { transmute(pointer_at(slot).unwrap()) };
        assert_eq!(unsafe { d(this, 5, -17, 19, 23, 29, 31) }, -12345);
        // Simulate a valid dispatch already loaded from the hook while the
        // object's current vtable pointer has changed. Forward original HRESULT.
        let mut other_table = [0usize; 1];
        unsafe { *(this.cast::<usize>()) = other_table.as_mut_ptr() as usize; }
        assert_eq!(unsafe { d(this, 5, -17, 19, 23, 29, 31) }, -12345);
        assert_eq!(TEST_CALLS.load(Ordering::Relaxed), 2);
        // Exact owned slot/protection restoration before releasing synthetic allocation.
        ENABLED.store(false, Ordering::Release);
        assert_ne!(unsafe { platform::VirtualProtect(page, 4096, 0x04, &mut old) }, 0);
        let atomic = unsafe { &*(slot as *const AtomicUsize) };
        assert!(atomic.compare_exchange(hook_dip as *const () as usize,
            fake_draw as *const () as usize, Ordering::AcqRel, Ordering::Acquire).is_ok());
        assert!(restore_protection(slot, old));
        assert_eq!(pointer_at(slot), Some(fake_draw as *const () as usize));
        assert_eq!(memory_info(slot).unwrap().protect, 0x02);
        assert_ne!(unsafe { VirtualFree(page, 0, 0x8000) }, 0);
        VTABLE.store(0, Ordering::Release);
        ORIGINAL.store(0, Ordering::Release);
        VERIFIED.store(false, Ordering::Release);
    }
}
