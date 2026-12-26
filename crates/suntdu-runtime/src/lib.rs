//! In-process SunTDU runtime hooks for the original 32-bit TDU 1.66A game.
//!
//! Binary parsing stays in `tdu-formats`. This crate owns only runtime integration
//! with the retail executable.

use std::fmt;

#[cfg(all(target_os = "windows", target_arch = "x86"))]
mod road_zone_probe;

pub mod retail_control {
    pub const ENV_PATH: &str = "SUNTDU_RETAIL_CAMERA_CONTROL";
    pub const BYTE_LEN: usize = 48;
    pub const FILE_BYTE_LEN: usize = 52;
    pub const STATUS_OFFSET: u64 = 48;
    pub const STATUS_RENDER_READY: u32 = 1;
    const MAGIC: u32 = 0x4355_4454;
    const VERSION: u32 = 2;
    const FLAG_ENABLED: u32 = 1;

    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct RetailCameraControl {
        pub sequence: u32,
        pub enabled: bool,
        pub position: [f32; 3],
        pub yaw: f32,
        pub pitch: f32,
        pub fov_y_radians: f32,
        pub move_speed: f32,
    }

    impl RetailCameraControl {
        pub fn sandbox_overlook() -> Self {
            let position = [43_311.0, 8.0, 47_515.0];
            let direction = [-11.0_f32, -2.0, -5.0];
            let horizontal = (direction[0] * direction[0] + direction[2] * direction[2]).sqrt();
            Self {
                sequence: 1,
                enabled: true,
                position,
                yaw: direction[0].atan2(-direction[2]),
                pitch: direction[1].atan2(horizontal),
                fov_y_radians: 60.0_f32.to_radians(),
                move_speed: 80.0,
            }
        }

        pub fn encode(self) -> [u8; BYTE_LEN] {
            let mut out = [0u8; BYTE_LEN];
            put_u32(&mut out, 0, MAGIC);
            put_u32(&mut out, 4, VERSION);
            put_u32(&mut out, 8, self.sequence);
            put_u32(&mut out, 12, if self.enabled { FLAG_ENABLED } else { 0 });
            put_f32(&mut out, 16, self.position[0]);
            put_f32(&mut out, 20, self.position[1]);
            put_f32(&mut out, 24, self.position[2]);
            put_f32(&mut out, 28, self.yaw);
            put_f32(&mut out, 32, self.pitch);
            put_f32(&mut out, 36, self.fov_y_radians);
            put_f32(&mut out, 40, self.move_speed);
            put_u32(&mut out, 44, self.sequence);
            out
        }

        pub fn decode(bytes: &[u8; BYTE_LEN]) -> Option<Self> {
            if get_u32(bytes, 0) != MAGIC || get_u32(bytes, 4) != VERSION {
                return None;
            }
            let sequence = get_u32(bytes, 8);
            if sequence == 0 || get_u32(bytes, 44) != sequence {
                return None;
            }
            let control = Self {
                sequence,
                enabled: get_u32(bytes, 12) & FLAG_ENABLED != 0,
                position: [get_f32(bytes, 16), get_f32(bytes, 20), get_f32(bytes, 24)],
                yaw: get_f32(bytes, 28),
                pitch: get_f32(bytes, 32),
                fov_y_radians: get_f32(bytes, 36),
                move_speed: get_f32(bytes, 40),
            };
            control.is_valid().then_some(control)
        }

        fn is_valid(&self) -> bool {
            self.position.into_iter().all(f32::is_finite)
                && self.yaw.is_finite()
                && self.pitch.is_finite()
                && self.fov_y_radians.is_finite()
                && self.move_speed.is_finite()
                && self.pitch.abs() < std::f32::consts::FRAC_PI_2
                && (0.1..=3.0).contains(&self.fov_y_radians)
                && (0.1..=10_000.0).contains(&self.move_speed)
        }
    }

    fn put_u32(bytes: &mut [u8; BYTE_LEN], offset: usize, value: u32) {
        bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    fn put_f32(bytes: &mut [u8; BYTE_LEN], offset: usize, value: f32) {
        put_u32(bytes, offset, value.to_bits());
    }

    fn get_u32(bytes: &[u8; BYTE_LEN], offset: usize) -> u32 {
        u32::from_le_bytes(
            bytes[offset..offset + 4]
                .try_into()
                .expect("four-byte field"),
        )
    }

    fn get_f32(bytes: &[u8; BYTE_LEN], offset: usize) -> f32 {
        f32::from_bits(get_u32(bytes, offset))
    }
}

pub const RUNTIME_NAME: &str = "SunTDU Runtime";

const ROAD_PROOF_ENV: &str = "SUNTDU_ROAD_DETAIL_PROOF";
const ROAD_ZONE_OBSERVE_ENV: &str = "SUNTDU_ROAD_ZONE_OBSERVE";
const RETAIL_WORLD_VIEWER_ENV: &str = "SUNTDU_RETAIL_WORLD_VIEWER";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallStatus {
    Disabled,
    Installed,
}

impl fmt::Display for InstallStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Disabled => f.write_str("disabled"),
            Self::Installed => f.write_str("installed"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallError {
    UnsupportedTarget,
    ModuleUnavailable,
    RetailInstanceUnavailable,
    RetailEarlyPatchMissing([u8; 5]),
    UnexpectedInitializePrologue([u8; 5]),
    EarlyPatchProtectionFailed,
    UnexpectedSandboxOverlaySite([u8; 13]),
    SandboxOverlayProtectionFailed,
    UnexpectedCameraBindCall([u8; 5]),
    CameraBindProtectionFailed,
    UnexpectedCreateAndUploadPrologue([u8; 5]),
    TrampolineAllocationFailed,
    TargetProtectionFailed,
    RoadZoneProofConflict,
    UnsupportedRetailExecutable,
    NativeSiteUnavailable(usize),
    PatchFinalizeFailed(&'static str),
    RoadZoneProbeFailed(&'static str),
}

impl fmt::Display for InstallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedTarget => {
                f.write_str("runtime hooks require 32-bit Windows (i686-pc-windows-msvc)")
            }
            Self::ModuleUnavailable => f.write_str("TDU executable module is unavailable"),
            Self::RetailInstanceUnavailable => {
                f.write_str("TDU game instance is unavailable for Retail World Viewer")
            }
            Self::RetailEarlyPatchMissing(found) => {
                write!(f, "Retail World Viewer startup patch is missing")?;
                for byte in found {
                    write!(f, " {byte:02X}")?;
                }
                Ok(())
            }
            Self::UnexpectedInitializePrologue(found) => {
                write!(f, "unexpected TDU initialize prologue")?;
                for byte in found {
                    write!(f, " {byte:02X}")?;
                }
                Ok(())
            }
            Self::EarlyPatchProtectionFailed => {
                f.write_str("failed to make TDU initialize patch writable")
            }
            Self::UnexpectedSandboxOverlaySite(found) => {
                write!(f, "unexpected TDU Sandbox overlay site")?;
                for byte in found {
                    write!(f, " {byte:02X}")?;
                }
                Ok(())
            }
            Self::SandboxOverlayProtectionFailed => {
                f.write_str("failed to make TDU Sandbox overlay site writable")
            }
            Self::UnexpectedCameraBindCall(found) => {
                write!(f, "unexpected TDU camera bind call site")?;
                for byte in found {
                    write!(f, " {byte:02X}")?;
                }
                Ok(())
            }
            Self::CameraBindProtectionFailed => {
                f.write_str("failed to make TDU camera bind call site writable")
            }
            Self::UnexpectedCreateAndUploadPrologue(found) => {
                write!(f, "unexpected TDU CreateAndUploadTexture prologue")?;
                for byte in found {
                    write!(f, " {byte:02X}")?;
                }
                Ok(())
            }
            Self::TrampolineAllocationFailed => {
                f.write_str("failed to allocate executable trampoline memory")
            }
            Self::TargetProtectionFailed => f.write_str("failed to make TDU hook target writable"),
            Self::UnsupportedRetailExecutable => f.write_str("unsupported retail executable SHA256 or image base"),
            Self::NativeSiteUnavailable(address) => write!(f, "retail native site unavailable at 0x{address:08X}"),
            Self::PatchFinalizeFailed(site) => write!(f, "retail patch readback/protection/cache verification failed at {site}"),
            Self::RoadZoneProofConflict => f.write_str("Road zone observation must not run with global Road Proof or retail world viewer patches"),
            Self::RoadZoneProbeFailed(reason) => write!(f, "road zone observation rejected: {reason}"),
        }
    }
}

impl std::error::Error for InstallError {}

pub fn retail_world_viewer_frame() {
    platform::retail_world_viewer_frame();
}

pub fn prepare_early_world_viewer() -> Result<(), InstallError> {
    platform::prepare_early_world_viewer()
}

/// True only for the explicit, independent diagnostic mode.
pub fn road_zone_observe_requested() -> bool {
    env_flag_enabled(ROAD_ZONE_OBSERVE_ENV)
}

/// Dedicated unique diagnostic logs, restricted to plain basenames in TEMP.
pub fn road_zone_log_path(proxy: bool) -> Option<std::path::PathBuf> {
    let name = std::env::var("SUNTDU_ROAD_ZONE_LOG_NAME")
        .unwrap_or_else(|_| "suntdu-road-zone-observe.log".into());
    let stem = name.strip_suffix(".log")?;
    if !name.starts_with("suntdu-road-zone-observe")
        || !name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.'))
    {
        return None;
    }
    Some(std::env::temp_dir().join(if proxy { format!("{stem}-proxy.log") } else { name }))
}
/// Bootstrap from a successful D3D9 CreateDevice, before returning the device to the game.
/// The observer preflight must have verified the exact retail executable.
pub unsafe fn road_zone_hook_device(device: *mut std::ffi::c_void, provider: *mut std::ffi::c_void) -> Result<(), InstallError> {
    #[cfg(all(target_os = "windows", target_arch = "x86"))]
    {
        unsafe { road_zone_probe::hook_device(device, provider) }.map_err(InstallError::RoadZoneProbeFailed)
    }
    #[cfg(not(all(target_os = "windows", target_arch = "x86")))]
    {
        let _ = (device, provider);
        Err(InstallError::UnsupportedTarget)
    }
}
pub fn install() -> Result<InstallStatus, InstallError> {
    let road_proof = env_flag_enabled(ROAD_PROOF_ENV);
    let road_zone_observe = env_flag_enabled(ROAD_ZONE_OBSERVE_ENV);
    let retail_world_viewer = env_flag_enabled(RETAIL_WORLD_VIEWER_ENV);
    if road_zone_observe && (road_proof || retail_world_viewer) {
        return Err(InstallError::RoadZoneProofConflict);
    }
    if !road_proof && !road_zone_observe && !retail_world_viewer {
        return Ok(InstallStatus::Disabled);
    }

    platform::install(road_proof, retail_world_viewer, road_zone_observe)?;
    Ok(InstallStatus::Installed)
}

/// The DllMain path reads into a fixed 128-byte buffer. Use the same
/// bounded ASCII interpretation before and after DLL load.
pub fn env_flag_value_enabled(value: &str) -> bool {
    if value.len() >= 128 || !value.is_ascii() { return false; }
    let value = value.trim_ascii();
    ["1", "true", "yes", "on"].iter().any(|flag| value.eq_ignore_ascii_case(flag))
}
fn env_flag_enabled(name: &str) -> bool {
    std::env::var_os(name).is_some_and(|value| value.to_str().is_some_and(env_flag_value_enabled))
}
pub fn native_patch_requested() -> bool {
    env_flag_enabled(ROAD_PROOF_ENV) || env_flag_enabled(RETAIL_WORLD_VIEWER_ENV)
}
pub const RETAIL_IMAGE_BASE: usize = 0x0040_0000;
pub fn verified_retail_executable(path: &std::path::Path) -> bool {
    #[cfg(target_os = "windows")]
    { retail_image::verified(path) }
    #[cfg(not(target_os = "windows"))]
    { let _ = path; false }
}

#[cfg(target_os = "windows")]
mod retail_image {
    use std::ffi::c_void;
    use std::ptr;
    #[link(name = "bcrypt")]
    unsafe extern "system" {
        fn BCryptOpenAlgorithmProvider(handle: *mut *mut c_void, id: *const u16,
            implementation: *const u16, flags: u32) -> i32;
        fn BCryptHash(handle: *mut c_void, secret: *const u8, secret_len: u32,
            input: *const u8, input_len: u32, output: *mut u8, output_len: u32) -> i32;
        fn BCryptCloseAlgorithmProvider(handle: *mut c_void, flags: u32) -> i32;
    }

    pub(super) fn sha256(bytes: &[u8]) -> Option<[u8; 32]> {
        let len = u32::try_from(bytes.len()).ok()?;
        let id = [83u16, 72, 65, 50, 53, 54, 0];
        let mut handle = ptr::null_mut();
        if unsafe { BCryptOpenAlgorithmProvider(&mut handle, id.as_ptr(), ptr::null(), 0) } < 0 {
            return None;
        }
        let mut hash = [0; 32];
        let status = unsafe { BCryptHash(handle, ptr::null(), 0, bytes.as_ptr(), len, hash.as_mut_ptr(), 32) };
        let closed = unsafe { BCryptCloseAlgorithmProvider(handle, 0) };
        (status >= 0 && closed >= 0).then_some(hash)
    }

    pub(super) fn verified(path: &std::path::Path) -> bool {
        const EXPECTED: [u8; 32] = [
            0x14,0x08,0x77,0x8d,0xe8,0x13,0x90,0x25,0x87,0xad,0x83,0x43,0x8b,0xce,0x52,0xa6,
            0x06,0xf8,0x89,0x5c,0x5d,0x74,0x47,0x87,0x62,0xad,0x1c,0x9c,0xf9,0x2d,0x5a,0x96,
        ];
        use std::io::Read;
        const MAX_EXE: u64 = 64 * 1024 * 1024;
        let Ok(file) = std::fs::File::open(path) else { return false; };
        if !file.metadata().is_ok_and(|m| m.len() <= MAX_EXE) { return false; }
        let mut bytes = Vec::new();
        file.take(MAX_EXE + 1).read_to_end(&mut bytes).is_ok()
            && bytes.len() as u64 <= MAX_EXE && sha256(&bytes) == Some(EXPECTED)
    }

}

#[cfg(any(test, all(target_os = "windows", target_arch = "x86")))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PatternError {
    InvalidDimensions,
    InvalidMipCount,
    SizeOverflow,
    DestinationTooSmall,
}

#[cfg(any(test, all(target_os = "windows", target_arch = "x86")))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RoadDetailProofSpec {
    hash: u64,
    authored_width: u16,
    authored_height: u16,
}

#[cfg(any(test, all(target_os = "windows", target_arch = "x86")))]
const ROAD_DETAIL_PROOF_SPECS: [RoadDetailProofSpec; 8] = [
    RoadDetailProofSpec {
        hash: 0x0000_545f_445f_3452, // R4_D_T
        authored_width: 1024,
        authored_height: 1024,
    },
    RoadDetailProofSpec {
        hash: 0x0030_305f_445f_3452, // R4_D_00
        authored_width: 2048,
        authored_height: 1024,
    },
    RoadDetailProofSpec {
        hash: 0x0030_305f_445f_3552, // R5_D_00
        authored_width: 2048,
        authored_height: 1024,
    },
    RoadDetailProofSpec {
        hash: 0x0031_305f_445f_3452, // R4_D_01
        authored_width: 1024,
        authored_height: 1024,
    },
    RoadDetailProofSpec {
        hash: 0x0032_305f_445f_3452, // R4_D_02
        authored_width: 1024,
        authored_height: 1024,
    },
    RoadDetailProofSpec {
        hash: 0x87db_e7e5_ebed_e2f8,
        authored_width: 256,
        authored_height: 256,
    },
    RoadDetailProofSpec {
        hash: 0x93b1_87d2_e0d6_e8db,
        authored_width: 256,
        authored_height: 128,
    },
    RoadDetailProofSpec {
        hash: 0xd7f5_edd8_f9ca_2020,
        authored_width: 256,
        authored_height: 256,
    },
];

#[cfg(any(test, all(target_os = "windows", target_arch = "x86")))]
fn road_detail_proof_spec(hash: u64) -> Option<&'static RoadDetailProofSpec> {
    ROAD_DETAIL_PROOF_SPECS
        .iter()
        .find(|spec| spec.hash == hash)
}

#[cfg(any(test, all(target_os = "windows", target_arch = "x86")))]
fn runtime_size_matches(spec: &RoadDetailProofSpec, width: u16, height: u16) -> bool {
    if width == 0
        || height == 0
        || !spec.authored_width.is_multiple_of(width)
        || !spec.authored_height.is_multiple_of(height)
    {
        return false;
    }

    let width_scale = spec.authored_width / width;
    let height_scale = spec.authored_height / height;
    width_scale == height_scale && width_scale.is_power_of_two()
}

#[cfg(any(test, all(target_os = "windows", target_arch = "x86")))]
fn required_bc1_bytes(width: u16, height: u16, mip_count: u8) -> Result<usize, PatternError> {
    if width == 0 || height == 0 {
        return Err(PatternError::InvalidDimensions);
    }
    let max_mips = u16::BITS - width.max(height).leading_zeros();
    if mip_count == 0 || u32::from(mip_count) > max_mips {
        return Err(PatternError::InvalidMipCount);
    }

    let mut width = u32::from(width);
    let mut height = u32::from(height);
    let mut total = 0usize;
    for _ in 0..mip_count {
        let blocks_x = width.div_ceil(4) as usize;
        let blocks_y = height.div_ceil(4) as usize;
        let level = blocks_x
            .checked_mul(blocks_y)
            .and_then(|blocks| blocks.checked_mul(8))
            .ok_or(PatternError::SizeOverflow)?;
        total = total.checked_add(level).ok_or(PatternError::SizeOverflow)?;
        width = (width / 2).max(1);
        height = (height / 2).max(1);
    }
    Ok(total)
}

#[cfg(any(test, all(target_os = "windows", target_arch = "x86")))]
fn rgb565(r: u8, g: u8, b: u8) -> u16 {
    ((u16::from(r) >> 3) << 11) | ((u16::from(g) >> 2) << 5) | (u16::from(b) >> 3)
}

#[cfg(any(test, all(target_os = "windows", target_arch = "x86")))]
fn write_bc1_proof_pattern(
    destination: &mut [u8],
    width: u16,
    height: u16,
    mip_count: u8,
) -> Result<usize, PatternError> {
    let required = required_bc1_bytes(width, height, mip_count)?;
    if destination.len() < required {
        return Err(PatternError::DestinationTooSmall);
    }

    let orange = rgb565(238, 96, 18);
    let blue = rgb565(24, 55, 225);
    let mut offset = 0usize;
    let mut width = u32::from(width);
    let mut height = u32::from(height);

    for mip in 0..mip_count {
        let blocks_x = width.div_ceil(4) as usize;
        let blocks_y = height.div_ceil(4) as usize;
        let tile_blocks = (16usize >> usize::from(mip.min(4))).max(1);

        for by in 0..blocks_y {
            for bx in 0..blocks_x {
                let color = if ((bx / tile_blocks) + (by / tile_blocks)) & 1 == 0 {
                    orange
                } else {
                    blue
                };
                destination[offset..offset + 2].copy_from_slice(&color.to_le_bytes());
                destination[offset + 2..offset + 4].copy_from_slice(&0u16.to_le_bytes());
                destination[offset + 4..offset + 8].fill(0);
                offset += 8;
            }
        }

        width = (width / 2).max(1);
        height = (height / 2).max(1);
    }

    Ok(offset)
}

#[cfg(all(target_os = "windows", target_arch = "x86"))]
mod platform {
    use super::{
        InstallError, PatternError, required_bc1_bytes, retail_control,
        retail_control::RetailCameraControl, road_detail_proof_spec, runtime_size_matches,
        write_bc1_proof_pattern,
    };
    use std::ffi::c_void;
    use std::fs::{File, OpenOptions};
    use std::io::{Read, Seek, SeekFrom, Write};
    use std::mem::{size_of, transmute};
    use std::ptr;
    use std::slice;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Mutex, OnceLock};

    type Bool = i32;
    type CreateAndUploadTextureFn = unsafe extern "C" fn(*mut u8) -> u8;
    type BindToRenderFn = unsafe extern "system" fn(*mut u8);

    const INITIALIZE_RVA: usize = 0x0057_C8F0;
    const INITIALIZE_EXPECTED: [u8; 5] = [0xA0, 0xE4, 0x05, 0x14, 0x01];
    const INITIALIZE_SKIP_MENU_PATCH: [u8; 5] = [0x31, 0xC0, 0x90, 0x90, 0x90];
    const SANDBOX_RESET_FLASH_RVA: usize = 0x0032_7013;
    const SANDBOX_RESET_FLASH_EXPECTED: [u8; 13] = [
        0x68, 0x18, 0xB2, 0xF0, 0x00, 0x8D, 0x44, 0x24, 0x20, 0x50, 0x8D, 0x4C, 0x24,
    ];
    const SANDBOX_RESET_FLASH_BYPASS: [u8; 13] = [
        0x31, 0xC0, 0x89, 0x86, 0x20, 0x32, 0x10, 0x00, 0xE9, 0x4F, 0x00, 0x00, 0x00,
    ];
    const CREATE_AND_UPLOAD_TEXTURE_RVA: usize = 0x0011_2980;
    const EXPECTED_PROLOGUE: [u8; 5] = [0x56, 0x8B, 0x74, 0x24, 0x08];
    const GAME_INSTANCE_PTR_RVA: usize = 0x00CE_7238;
    const CAMERA_BIND_CALL_RVA: usize = 0x004A_DF4B;
    const CAMERA_BIND_TARGET_RVA: usize = 0x004E_3B10;
    const CAMERA_BIND_CALL_EXPECTED: [u8; 5] = [0xE8, 0xC0, 0x5B, 0x03, 0x00];
    const DEFAULT_CAMERA_OFFSET: usize = 144;
    // The camera bridge receives GSCamera directly from the native call site.
    const ACTIVE_CAMERA_OFFSET: usize = 512;
    const CAMERA_WORLD_POSITION_OFFSET: usize = 256;
    const CAMERA_WORLD_TARGET_OFFSET: usize = 272;
    const CAMERA_LOCAL_POSITION_OFFSET: usize = 288;
    const CAMERA_LOCAL_TARGET_OFFSET: usize = 304;
    const CAMERA_UP_OFFSET: usize = 320;
    pub(super) const STREAM_ORIGIN_SELECTOR_RVA: usize = 0x00BA_496C;
    pub(super) const STREAM_ORIGIN_A_RVA: usize = 0x00BA_C250;
    pub(super) const STREAM_ORIGIN_B_RVA: usize = 0x00BA_49A0;
    const WISHED_GAME_MODE_OFFSET: usize = 0xE8;
    const ACTIVE_GAME_MODE_OFFSET: usize = 0x100;
    const PREVIOUS_GAME_MODE_OFFSET: usize = 0x104;
    const PENDING_GAME_MODE_CHANGE_OFFSET: usize = 0x108;
    const GM_SANDBOX: i32 = 12;
    const VIEW_FORMAT_DXT1: u32 = 23;
    const VIEW_FORMAT_SRGB_DXT1: u32 = 51;
    const TEXTURE_TEXELS_OFFSET: usize = 0x30;

    const PAGE_EXECUTE_READWRITE: u32 = 0x40;
    const MEM_COMMIT: u32 = 0x1000;
    const MEM_RESERVE: u32 = 0x2000;
    const MEM_RELEASE: u32 = 0x8000;

    static INSTALL_RESULT: OnceLock<Result<(), InstallError>> = OnceLock::new();
    static ORIGINAL_CREATE_AND_UPLOAD: AtomicUsize = AtomicUsize::new(0);
    static LOG: OnceLock<Option<Mutex<File>>> = OnceLock::new();
    static CAMERA_CONTROL_FILE: OnceLock<Mutex<File>> = OnceLock::new();
    static CAMERA_APPLY_LOGGED: AtomicUsize = AtomicUsize::new(0);
    static CAMERA_BIND_FRAMES: AtomicUsize = AtomicUsize::new(0);
    static CAMERA_READY_PUBLISHED: AtomicUsize = AtomicUsize::new(0);
    const CAMERA_READY_FRAME_THRESHOLD: usize = 120;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetModuleHandleW(module_name: *const u16) -> *mut c_void;
        pub(super) fn GetCurrentProcess() -> *mut c_void;
        fn VirtualAlloc(
            address: *mut c_void,
            size: usize,
            allocation_type: u32,
            protect: u32,
        ) -> *mut c_void;
        fn VirtualFree(address: *mut c_void, size: usize, free_type: u32) -> Bool;
        pub(super) fn VirtualProtect(
            address: *mut c_void,
            size: usize,
            new_protect: u32,
            old_protect: *mut u32,
        ) -> Bool;
        fn FlushInstructionCache(process: *mut c_void, address: *const c_void, size: usize)
        -> Bool;
    }

    #[repr(C)]
    #[derive(Default)]
    pub(super) struct MemoryInfo {
        pub(super) base: usize,
        pub(super) allocation: usize,
        allocation_protect: u32,
        pub(super) region_size: usize,
        state: u32,
        pub(super) protect: u32,
        kind: u32,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn ReadProcessMemory(process: *mut c_void, address: *const c_void, buffer: *mut c_void,
            size: usize, bytes_read: *mut usize) -> i32;
        fn VirtualQuery(address: *const c_void, info: *mut MemoryInfo, length: usize) -> usize;
    }

    pub(super) fn read_memory<const N: usize>(address: usize) -> Option<[u8; N]> {
        if address == 0 || address.checked_add(N).is_none() { return None; }
        let mut bytes = [0; N];
        let mut count = 0;
        let ok = unsafe { ReadProcessMemory(GetCurrentProcess(), address as *const c_void,
            bytes.as_mut_ptr().cast(), N, &mut count) };
        (ok != 0 && count == N).then_some(bytes)
    }

    pub(super) fn memory_info(address: usize) -> Option<MemoryInfo> {
        let mut info = MemoryInfo::default();
        let len = unsafe { VirtualQuery(address as *const c_void, &mut info, size_of::<MemoryInfo>()) };
        (len == size_of::<MemoryInfo>() && info.state == 0x1000 && info.protect & 0x100 == 0).then_some(info)
    }

    fn writable_range(address: usize, size: usize) -> bool {
        let Some(end) = address.checked_add(size) else { return false; };
        let mut cursor = address;
        while cursor < end {
            let Some(info) = memory_info(cursor) else { return false; };
            if !matches!(info.protect & 0xff, 0x04 | 0x08 | 0x40 | 0x80) { return false; }
            let Some(next) = info.base.checked_add(info.region_size) else { return false; };
            if next <= cursor { return false; }
            cursor = next.min(end);
        }
        address != 0 && size != 0
    }

    fn site<const N: usize>(module: *mut u8, rva: usize) -> Result<(*mut u8, [u8; N]), InstallError> {
        let address = (module as usize).checked_add(rva).ok_or(InstallError::NativeSiteUnavailable(rva))?;
        let bytes = read_memory(address).ok_or(InstallError::NativeSiteUnavailable(address))?;
        Ok((address as *mut u8, bytes))
    }

    fn finalize_patch<const N: usize>(target: *mut u8, expected: [u8; N], old_protect: u32,
        label: &'static str) -> Result<(), InstallError> {
        let mut ignored = 0;
        let restored = unsafe { VirtualProtect(target.cast(), N, old_protect, &mut ignored) } != 0
            && memory_info(target as usize).is_some_and(|info| info.protect == old_protect);
        let flushed = unsafe { FlushInstructionCache(GetCurrentProcess(), target.cast(), N) } != 0;
        if !restored || !flushed || read_memory(target as usize) != Some(expected) {
            return Err(InstallError::PatchFinalizeFailed(label));
        }
        Ok(())
    }

    pub(super) fn install(
        road_proof: bool, retail_world_viewer: bool, road_zone_observe: bool,
    ) -> Result<(), InstallError> {
        INSTALL_RESULT
            .get_or_init(|| unsafe { install_inner(road_proof, retail_world_viewer, road_zone_observe) })
            .clone()
    }

    fn log_file() -> &'static Option<Mutex<File>> {
        LOG.get_or_init(|| {
            if super::env_flag_enabled(super::ROAD_ZONE_OBSERVE_ENV) {
                OpenOptions::new().create_new(true).write(true)
                    .open(super::road_zone_log_path(false)?).ok().map(Mutex::new)
            } else {
                OpenOptions::new().create(true).write(true).truncate(true)
                    .open(std::env::temp_dir().join("suntdu-runtime.log")).ok().map(Mutex::new)
            }
        })
    }

    fn camera_control_file() -> Option<&'static Mutex<File>> {
        if let Some(file) = CAMERA_CONTROL_FILE.get() { return Some(file); }
        let path = std::env::var_os(retail_control::ENV_PATH)?;
        let file = OpenOptions::new().read(true).write(true).open(path).ok()?;
        let _ = CAMERA_CONTROL_FILE.set(Mutex::new(file));
        CAMERA_CONTROL_FILE.get()
    }

    fn read_camera_control() -> Option<RetailCameraControl> {
        let lock = camera_control_file()?;
        let mut file = lock.lock().ok()?;
        let mut bytes = [0u8; retail_control::BYTE_LEN];
        file.seek(SeekFrom::Start(0)).ok()?;
        file.read_exact(&mut bytes).ok()?;
        let mut confirm = [0u8; retail_control::BYTE_LEN];
        file.seek(SeekFrom::Start(0)).ok()?;
        file.read_exact(&mut confirm).ok()?;
        if bytes != confirm { return None; }
        RetailCameraControl::decode(&bytes)
    }

    fn publish_camera_status(status: u32) -> bool {
        let Some(lock) = camera_control_file() else { return false; };
        let Ok(mut file) = lock.lock() else { return false; };
        file.seek(SeekFrom::Start(retail_control::STATUS_OFFSET))
            .and_then(|_| file.write_all(&status.to_le_bytes()))
            .and_then(|_| file.flush()).is_ok()
    }

    pub(super) fn retail_world_viewer_frame() {}

    unsafe extern "system" fn hook_bind_to_render(camera_system: *mut u8) {
        let applied = read_camera_control()
            .filter(|control| control.enabled)
            .and_then(|control| unsafe { apply_retail_camera(camera_system, control) });

        let module = unsafe { GetModuleHandleW(ptr::null()) } as *mut u8;
        if module.is_null() {
            return;
        }
        let original: BindToRenderFn =
            unsafe { transmute(module.add(CAMERA_BIND_TARGET_RVA) as *const ()) };
        unsafe {
            original(camera_system);
        }

        if let Some((camera, control)) = applied {
            let frame = CAMERA_BIND_FRAMES.fetch_add(1, Ordering::Relaxed) + 1;

            if CAMERA_APPLY_LOGGED.swap(1, Ordering::Relaxed) == 0 {
                log_line(&format!(
                    "RETAIL_CAMERA_CONTROL camera={camera:p} position={:.2},{:.2},{:.2} yaw={:.4} pitch={:.4}",
                    control.position[0],
                    control.position[1],
                    control.position[2],
                    control.yaw,
                    control.pitch
                ));
            }

            if frame >= CAMERA_READY_FRAME_THRESHOLD
                && CAMERA_READY_PUBLISHED.load(Ordering::Acquire) == 0
                && publish_camera_status(retail_control::STATUS_RENDER_READY)
                && CAMERA_READY_PUBLISHED.swap(1, Ordering::AcqRel) == 0 {
                log_line(&format!("RETAIL_CAMERA_RENDER_READY frames={frame}"));
            }
        }
    }

    unsafe fn apply_retail_camera(
        camera_system: *mut u8,
        control: RetailCameraControl,
    ) -> Option<(*mut u8, RetailCameraControl)> {
        if camera_system.is_null() {
            return None;
        }
        let module = unsafe { GetModuleHandleW(ptr::null()) } as *mut u8;
        if module.is_null() {
            return None;
        }

        let camera =
            unsafe { ptr::read(camera_system.add(ACTIVE_CAMERA_OFFSET).cast::<*mut u8>()) };
        if camera.is_null() {
            return None;
        }

        let cos_pitch = control.pitch.cos();
        let forward = [
            control.yaw.sin() * cos_pitch,
            control.pitch.sin(),
            -control.yaw.cos() * cos_pitch,
        ];
        let target_distance = 20.0_f32;
        let target = [
            control.position[0] + forward[0] * target_distance,
            control.position[1] + forward[1] * target_distance,
            control.position[2] + forward[2] * target_distance,
        ];

        let origin_rva = if unsafe { *module.add(STREAM_ORIGIN_SELECTOR_RVA) } != 0 {
            STREAM_ORIGIN_B_RVA
        } else {
            STREAM_ORIGIN_A_RVA
        };
        let origin_ptr = unsafe { module.add(origin_rva).cast::<f32>() };
        let origin = [
            unsafe { ptr::read_unaligned(origin_ptr) },
            unsafe { ptr::read_unaligned(origin_ptr.add(1)) },
            unsafe { ptr::read_unaligned(origin_ptr.add(2)) },
        ];

        unsafe {
            apply_camera_game(camera, control.position, target, origin);
            apply_camera_game(
                camera_system.add(DEFAULT_CAMERA_OFFSET),
                control.position,
                target,
                origin,
            );
        }

        Some((camera, control))
    }

    unsafe fn apply_camera_game(
        camera: *mut u8,
        position: [f32; 3],
        target: [f32; 3],
        origin: [f32; 3],
    ) {
        unsafe {
            write_vec4(camera, CAMERA_WORLD_POSITION_OFFSET, position, 1.0);
            write_vec4(camera, CAMERA_WORLD_TARGET_OFFSET, target, 1.0);
            write_vec4(
                camera,
                CAMERA_LOCAL_POSITION_OFFSET,
                [
                    position[0] - origin[0],
                    position[1] - origin[1],
                    position[2] - origin[2],
                ],
                1.0,
            );
            write_vec4(
                camera,
                CAMERA_LOCAL_TARGET_OFFSET,
                [
                    target[0] - origin[0],
                    target[1] - origin[1],
                    target[2] - origin[2],
                ],
                1.0,
            );
            write_vec4(camera, CAMERA_UP_OFFSET, [0.0, 1.0, 0.0], 0.0);
        }
    }

    unsafe fn write_vec4(base: *mut u8, offset: usize, xyz: [f32; 3], w: f32) {
        let destination = unsafe { base.add(offset).cast::<f32>() };
        unsafe {
            ptr::write_unaligned(destination, xyz[0]);
            ptr::write_unaligned(destination.add(1), xyz[1]);
            ptr::write_unaligned(destination.add(2), xyz[2]);
            ptr::write_unaligned(destination.add(3), w);
        }
    }

    pub(super) fn log_line(line: &str) {
        let Some(lock) = log_file() else {
            return;
        };
        let Ok(mut file) = lock.lock() else {
            return;
        };
        let _ = writeln!(file, "{line}");
        let _ = file.flush();
    }

    unsafe fn install_inner(
        road_proof: bool,
        retail_world_viewer: bool,
        road_zone_observe: bool,
    ) -> Result<(), InstallError> {
        let module = unsafe { GetModuleHandleW(ptr::null()) };
        if module.is_null() {
            return Err(InstallError::ModuleUnavailable);
        }
        let module = module as *mut u8;
        if (road_proof || retail_world_viewer)
            && (module as usize != super::RETAIL_IMAGE_BASE
                || !std::env::current_exe().is_ok_and(|path| super::verified_retail_executable(&path))) {
            return Err(InstallError::UnsupportedRetailExecutable);
        }
        if retail_world_viewer {
            unsafe { verify_early_world_viewer_patch(module)?; }
            preflight_world_viewer(module)?;
            world_instance(module)?;
        }
        if road_proof {
            let (_, found) = site::<5>(module, CREATE_AND_UPLOAD_TEXTURE_RVA)?;
            if found != EXPECTED_PROLOGUE {
                return Err(InstallError::UnexpectedCreateAndUploadPrologue(found));
            }
        }
        if retail_world_viewer {
            unsafe {
                bypass_sandbox_flash_overlay(module)?;
                install_camera_bind_bridge(module)?;
                force_retail_world_viewer(module)?;
            }
        }
        if road_proof {
            unsafe {
                install_road_proof(module)?;
            }
        }
        if road_zone_observe {
            if log_file().is_none() {
                return Err(InstallError::RoadZoneProbeFailed("cannot create fresh observation log in TEMP"));
            }
            super::road_zone_probe::install(module)?;
        }

        log_line(&format!(
            "RUNTIME_FEATURES road_proof={} retail_world_viewer={} road_zone_observe={}",
            road_proof as u8, retail_world_viewer as u8, road_zone_observe as u8
        ));
        Ok(())
    }

    fn preflight_world_viewer(module: *mut u8) -> Result<(), InstallError> {
        let (_, overlay) = site::<13>(module, SANDBOX_RESET_FLASH_RVA)?;
        if overlay != SANDBOX_RESET_FLASH_EXPECTED {
            return Err(InstallError::UnexpectedSandboxOverlaySite(overlay));
        }
        let (_, bind) = site::<5>(module, CAMERA_BIND_CALL_RVA)?;
        if bind != CAMERA_BIND_CALL_EXPECTED {
            return Err(InstallError::UnexpectedCameraBindCall(bind));
        }
        site::<4>(module, GAME_INSTANCE_PTR_RVA)?;
        Ok(())
    }

    fn world_instance(module: *mut u8) -> Result<*mut u8, InstallError> {
        let (_, bytes) = site::<4>(module, GAME_INSTANCE_PTR_RVA)?;
        let instance = u32::from_le_bytes(bytes) as usize;
        let address = instance.checked_add(WISHED_GAME_MODE_OFFSET)
            .ok_or(InstallError::RetailInstanceUnavailable)?;
        let length = PENDING_GAME_MODE_CHANGE_OFFSET + 1 - WISHED_GAME_MODE_OFFSET;
        if instance == 0 || !writable_range(address, length) {
            return Err(InstallError::RetailInstanceUnavailable);
        }
        Ok(instance as *mut u8)
    }

    pub(super) fn prepare_early_world_viewer() -> Result<(), InstallError> {
        let module = unsafe { GetModuleHandleW(ptr::null()) };
        if module.is_null() {
            return Err(InstallError::ModuleUnavailable);
        }
        let module = module as *mut u8;
        if module as usize != super::RETAIL_IMAGE_BASE {
            return Err(InstallError::UnsupportedRetailExecutable);
        }
        // Under loader lock use bounded Kernel32 reads, not disk hashing.
        preflight_world_viewer(module)?;
        let (target, found) = site::<5>(module, INITIALIZE_RVA)?;
        if found == INITIALIZE_SKIP_MENU_PATCH {
            return Ok(());
        }
        if found != INITIALIZE_EXPECTED {
            return Err(InstallError::UnexpectedInitializePrologue(found));
        }

        let mut old_protect = 0u32;
        if unsafe {
            VirtualProtect(
                target.cast(),
                INITIALIZE_SKIP_MENU_PATCH.len(),
                PAGE_EXECUTE_READWRITE,
                &mut old_protect,
            )
        } == 0
        {
            return Err(InstallError::EarlyPatchProtectionFailed);
        }

        unsafe {
            ptr::copy_nonoverlapping(
                INITIALIZE_SKIP_MENU_PATCH.as_ptr(),
                target,
                INITIALIZE_SKIP_MENU_PATCH.len(),
            );
        }

        finalize_patch(target, INITIALIZE_SKIP_MENU_PATCH, old_protect, "initialize")
    }

    unsafe fn verify_early_world_viewer_patch(module: *mut u8) -> Result<(), InstallError> {
        let (target, found) = site::<5>(module, INITIALIZE_RVA)?;
        if found != INITIALIZE_SKIP_MENU_PATCH {
            return Err(InstallError::RetailEarlyPatchMissing(found));
        }
        log_line(&format!(
            "RETAIL_WORLD_EARLY_PATCH target={target:p} bytes={found:02X?}"
        ));
        Ok(())
    }

    unsafe fn bypass_sandbox_flash_overlay(module: *mut u8) -> Result<(), InstallError> {
        let (target, found) = site::<13>(module, SANDBOX_RESET_FLASH_RVA)?;
        if found == SANDBOX_RESET_FLASH_BYPASS {
            return Ok(());
        }
        if found != SANDBOX_RESET_FLASH_EXPECTED {
            return Err(InstallError::UnexpectedSandboxOverlaySite(found));
        }

        let mut old_protect = 0u32;
        if unsafe {
            VirtualProtect(
                target.cast(),
                SANDBOX_RESET_FLASH_BYPASS.len(),
                PAGE_EXECUTE_READWRITE,
                &mut old_protect,
            )
        } == 0
        {
            return Err(InstallError::SandboxOverlayProtectionFailed);
        }

        unsafe {
            ptr::copy_nonoverlapping(
                SANDBOX_RESET_FLASH_BYPASS.as_ptr(),
                target,
                SANDBOX_RESET_FLASH_BYPASS.len(),
            );
        }

        finalize_patch(target, SANDBOX_RESET_FLASH_BYPASS, old_protect, "sandbox overlay")?;
        log_line(&format!(
            "RETAIL_WORLD_FLASH_BYPASS target={target:p} bytes={SANDBOX_RESET_FLASH_BYPASS:02X?}"
        ));
        Ok(())
    }

    unsafe fn install_camera_bind_bridge(module: *mut u8) -> Result<(), InstallError> {
        let (site, found) = site::<5>(module, CAMERA_BIND_CALL_RVA)?;
        if found != CAMERA_BIND_CALL_EXPECTED {
            return Err(InstallError::UnexpectedCameraBindCall(found));
        }

        let mut old_protect = 0u32;
        if unsafe {
            VirtualProtect(
                site.cast(),
                found.len(),
                PAGE_EXECUTE_READWRITE,
                &mut old_protect,
            )
        } == 0
        {
            return Err(InstallError::CameraBindProtectionFailed);
        }

        let destination = hook_bind_to_render as *const () as usize;
        let next = unsafe { site.add(5) } as usize;
        let relative = destination.wrapping_sub(next) as u32;
        unsafe {
            site.write(0xE8);
            ptr::copy_nonoverlapping(relative.to_le_bytes().as_ptr(), site.add(1), 4);
        }

        let mut expected = [0xE8, 0, 0, 0, 0];
        expected[1..].copy_from_slice(&relative.to_le_bytes());
        finalize_patch(site, expected, old_protect, "camera bind")?;
        log_line(&format!("RETAIL_CAMERA_BIND_BRIDGE site={site:p}"));
        Ok(())
    }

    unsafe fn force_retail_world_viewer(module: *mut u8) -> Result<(), InstallError> {
        let instance = world_instance(module)?;
        let wished = unsafe { read_unaligned::<i32>(instance, WISHED_GAME_MODE_OFFSET) };
        let active = unsafe { read_unaligned::<i32>(instance, ACTIVE_GAME_MODE_OFFSET) };
        let previous = unsafe { read_unaligned::<i32>(instance, PREVIOUS_GAME_MODE_OFFSET) };
        let pending = unsafe { *instance.add(PENDING_GAME_MODE_CHANGE_OFFSET) };

        if active != GM_SANDBOX {
            unsafe {
                ptr::write_unaligned(
                    instance.add(PREVIOUS_GAME_MODE_OFFSET).cast::<i32>(),
                    active,
                );
            }
        }
        unsafe {
            ptr::write_unaligned(
                instance.add(WISHED_GAME_MODE_OFFSET).cast::<i32>(),
                GM_SANDBOX,
            );
            ptr::write_unaligned(
                instance.add(ACTIVE_GAME_MODE_OFFSET).cast::<i32>(),
                GM_SANDBOX,
            );
            *instance.add(PENDING_GAME_MODE_CHANGE_OFFSET) = 0;
        }

        log_line(&format!(
            "RETAIL_WORLD_FORCED instance={instance:p} wished={wished}->{GM_SANDBOX} active={active}->{GM_SANDBOX} previous={previous} pending={pending}->0"
        ));
        Ok(())
    }

    unsafe fn install_road_proof(module: *mut u8) -> Result<(), InstallError> {
        let (target, found) = site::<5>(module, CREATE_AND_UPLOAD_TEXTURE_RVA)?;
        if found != EXPECTED_PROLOGUE {
            log_line(&format!(
                "HOOK_REJECT module={module:p} target={target:p} prologue={found:02X?}"
            ));
            return Err(InstallError::UnexpectedCreateAndUploadPrologue(found));
        }

        let trampoline = unsafe {
            VirtualAlloc(
                ptr::null_mut(),
                16,
                MEM_COMMIT | MEM_RESERVE,
                PAGE_EXECUTE_READWRITE,
            )
        } as *mut u8;
        if trampoline.is_null() {
            return Err(InstallError::TrampolineAllocationFailed);
        }

        unsafe {
            ptr::copy_nonoverlapping(target, trampoline, EXPECTED_PROLOGUE.len());
            write_jump(
                trampoline.add(EXPECTED_PROLOGUE.len()),
                target.add(EXPECTED_PROLOGUE.len()) as usize,
            );
        }

        if unsafe { FlushInstructionCache(GetCurrentProcess(), trampoline.cast(), 10) } == 0 {
            unsafe { VirtualFree(trampoline.cast(), 0, MEM_RELEASE); }
            return Err(InstallError::PatchFinalizeFailed("road proof trampoline"));
        }
        ORIGINAL_CREATE_AND_UPLOAD.store(trampoline as usize, Ordering::Release);

        let mut old_protect = 0u32;
        if unsafe {
            VirtualProtect(
                target.cast(),
                EXPECTED_PROLOGUE.len(),
                PAGE_EXECUTE_READWRITE,
                &mut old_protect,
            )
        } == 0
        {
            ORIGINAL_CREATE_AND_UPLOAD.store(0, Ordering::Release);
            unsafe {
                VirtualFree(trampoline.cast(), 0, MEM_RELEASE);
            }
            return Err(InstallError::TargetProtectionFailed);
        }

        unsafe {
            write_jump(target, hook_create_and_upload_texture as *const () as usize);
        }

        let relative = (hook_create_and_upload_texture as *const () as usize)
            .wrapping_sub(target as usize + 5) as u32;
        let mut expected = [0xE9, 0, 0, 0, 0];
        expected[1..].copy_from_slice(&relative.to_le_bytes());
        finalize_patch(target, expected, old_protect, "road proof hook")?;
        log_line(&format!(
            "HOOK_INSTALLED module={module:p} target={target:p} trampoline={trampoline:p} protect_restored=true cache_flushed=true"
        ));
        Ok(())
    }

    unsafe fn write_jump(source: *mut u8, destination: usize) {
        let next = unsafe { source.add(5) } as usize;
        let relative = destination.wrapping_sub(next) as u32;
        unsafe {
            source.write(0xE9);
            ptr::copy_nonoverlapping(relative.to_le_bytes().as_ptr(), source.add(1), 4);
        }
    }

    unsafe extern "C" fn hook_create_and_upload_texture(texture: *mut u8) -> u8 {
        if !texture.is_null() {
            unsafe {
                try_apply_road_proof(texture);
            }
        }

        let original = ORIGINAL_CREATE_AND_UPLOAD.load(Ordering::Acquire);
        if original == 0 {
            return 0;
        }
        let original: CreateAndUploadTextureFn = unsafe { transmute(original) };
        unsafe { original(texture) }
    }

    unsafe fn try_apply_road_proof(texture: *mut u8) {
        let Some(header) = read_memory::<TEXTURE_TEXELS_OFFSET>(texture as usize) else { return; };
        let hash = u64::from_le_bytes(header[0..8].try_into().unwrap());
        let Some(spec) = road_detail_proof_spec(hash) else {
            return;
        };

        let width = u16::from_le_bytes(header[8..10].try_into().unwrap());
        let height = u16::from_le_bytes(header[10..12].try_into().unwrap());
        let mip_count = header[14];
        let flags = u32::from_le_bytes(header[16..20].try_into().unwrap());
        let view_format = u32::from_le_bytes(header[28..32].try_into().unwrap());
        if !runtime_size_matches(spec, width, height)
            || !matches!(view_format, VIEW_FORMAT_DXT1 | VIEW_FORMAT_SRGB_DXT1)
        {
            log_line(&format!(
                "ROAD_PROOF_REJECT hash=0x{hash:016X} size={width}x{height} authored={}x{} mips={mip_count} flags=0x{flags:08X} format={view_format}",
                spec.authored_width, spec.authored_height
            ));
            return;
        }

        let required = match required_bc1_bytes(width, height, mip_count) {
            Ok(required) => required,
            Err(error) => {
                reject_pattern(hash, width, height, mip_count, view_format, error);
                return;
            }
        };
        let Some(address) = (texture as usize).checked_add(TEXTURE_TEXELS_OFFSET) else { return; };
        if !writable_range(address, required) {
            log_line("ROAD_PROOF_REJECT texel memory range is not committed and writable");
            return;
        }
        // The supported native upload call supplies the live texture object.
        // Mapped-page protection is an additional guard, not heap extent evidence.
        let texels = unsafe { slice::from_raw_parts_mut(address as *mut u8, required) };
        match write_bc1_proof_pattern(texels, width, height, mip_count) {
            Ok(written) => {
                log_line(&format!(
                    "ROAD_PROOF_APPLIED hash=0x{hash:016X} size={width}x{height} authored={}x{} mips={mip_count} flags=0x{flags:08X} format={view_format} bytes={written}",
                    spec.authored_width, spec.authored_height
                ));
            }
            Err(error) => reject_pattern(hash, width, height, mip_count, view_format, error),
        }
    }

    fn reject_pattern(
        hash: u64,
        width: u16,
        height: u16,
        mip_count: u8,
        view_format: u32,
        error: PatternError,
    ) {
        log_line(&format!(
            "ROAD_PROOF_ERROR hash=0x{hash:016X} size={width}x{height} mips={mip_count} format={view_format} error={error:?}"
        ));
    }

    unsafe fn read_unaligned<T: Copy>(base: *const u8, offset: usize) -> T {
        unsafe { ptr::read_unaligned(base.add(offset).cast::<T>()) }
    }
}

#[cfg(not(all(target_os = "windows", target_arch = "x86")))]
mod platform {
    use super::InstallError;

    pub(super) fn retail_world_viewer_frame() {}

    pub(super) fn prepare_early_world_viewer() -> Result<(), InstallError> {
        Err(InstallError::UnsupportedTarget)
    }

    pub(super) fn install(
        _road_proof: bool,
        _retail_world_viewer: bool,
        _road_zone_observe: bool,
    ) -> Result<(), InstallError> {
        Err(InstallError::UnsupportedTarget)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        required_bc1_bytes, rgb565, road_detail_proof_spec, runtime_size_matches,
        write_bc1_proof_pattern,
    };

    #[test]
    fn shared_feature_flags_reject_ambiguous_values() {
        for enabled in ["1", "true", " TRUE ", "yes", "On"] {
            assert!(super::env_flag_value_enabled(enabled));
        }
        for disabled in ["", "0", "false", "1foo", "true-ish", "é"] {
            assert!(!super::env_flag_value_enabled(disabled));
        }
        assert!(!super::env_flag_value_enabled(&format!("{}1", " ".repeat(128))));
    }

    #[test]
    fn bc1_rejects_mips_beyond_physical_chain() {
        assert!(required_bc1_bytes(8, 4, 4).is_ok());
        assert!(required_bc1_bytes(8, 4, 5).is_err());
        assert!(required_bc1_bytes(1, 1, 2).is_err());
        assert!(required_bc1_bytes(1, 1, 0).is_err());
    }

    #[test]
    fn camera_record_rejects_uncommitted_generation() {
        use super::retail_control::{RetailCameraControl, BYTE_LEN};
        let control = RetailCameraControl::sandbox_overlook();
        let mut bytes = control.encode();
        assert_eq!(RetailCameraControl::decode(&bytes), Some(control));
        bytes[BYTE_LEN - 4..].copy_from_slice(&0u32.to_le_bytes());
        assert_eq!(RetailCameraControl::decode(&bytes), None);
    }

    #[test]
    fn rgb565_encodes_primary_colors() {
        assert_eq!(rgb565(255, 0, 0), 0xF800);
        assert_eq!(rgb565(0, 255, 0), 0x07E0);
        assert_eq!(rgb565(0, 0, 255), 0x001F);
    }

    #[test]
    fn bc1_pattern_fills_complete_mip_chain() {
        let required = required_bc1_bytes(8, 8, 4).unwrap();
        assert_eq!(required, 32 + 8 + 8 + 8);

        let mut bytes = vec![0xCD; required];
        let written = write_bc1_proof_pattern(&mut bytes, 8, 8, 4).unwrap();
        assert_eq!(written, required);
        assert!(!bytes.iter().any(|&byte| byte == 0xCD));
    }

    #[test]
    fn bc1_pattern_rejects_short_destination() {
        let mut bytes = [0u8; 7];
        assert!(write_bc1_proof_pattern(&mut bytes, 4, 4, 1).is_err());
    }

    #[test]
    fn road_proof_covers_resolved_r4_and_r5_detail_variants() {
        let r4 = road_detail_proof_spec(0x0030_305f_445f_3452).unwrap();
        assert_eq!((r4.authored_width, r4.authored_height), (2048, 1024));
        assert!(runtime_size_matches(r4, 2048, 1024));
        assert!(runtime_size_matches(r4, 1024, 512));
        assert!(!runtime_size_matches(r4, 1024, 1024));

        let r5 = road_detail_proof_spec(0x0030_305f_445f_3552).unwrap();
        assert_eq!((r5.authored_width, r5.authored_height), (2048, 1024));
        assert!(road_detail_proof_spec(0x0031_305f_445f_3452).is_some());
        assert!(road_detail_proof_spec(0x0032_305f_445f_3452).is_some());
        assert!(road_detail_proof_spec(0x87db_e7e5_ebed_e2f8).is_some());
        assert!(road_detail_proof_spec(0x0000_3130_5f4c_4f53).is_none());
    }
}
