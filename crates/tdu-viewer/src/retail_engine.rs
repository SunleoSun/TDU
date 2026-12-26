use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use suntdu_runtime::retail_control::{self, RetailCameraControl};
use tdu_assets::terrain::SectorTerrain;
use tdu_assets::world::{
    HAWAII_AREA_COLUMNS, HAWAII_AREA_ROWS, HAWAII_SECTOR_COLUMNS, HAWAII_SECTOR_ROWS,
    HAWAII_SECTOR_SIZE, HawaiiSectorCell,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl HostRect {
    pub fn new(x: i32, y: i32, width: i32, height: i32) -> Self {
        Self {
            x,
            y,
            width: width.max(1),
            height: height.max(1),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RetailEnginePhase {
    Stopped,
    Launching,
    Running,
    Embedded,
    CloseRequested,
    Exited,
}

const RETAIL_CAMERA_GROUND_CLEARANCE: f32 = 1.5;
pub const RETAIL_WORLD_WIDTH: f32 =
    (HAWAII_AREA_COLUMNS as f32) * (HAWAII_SECTOR_COLUMNS as f32) * HAWAII_SECTOR_SIZE as f32;
pub const RETAIL_WORLD_DEPTH: f32 =
    (HAWAII_AREA_ROWS as f32) * (HAWAII_SECTOR_ROWS as f32) * HAWAII_SECTOR_SIZE as f32;

struct RetailGroundSafety {
    hawaii_root: Option<PathBuf>,
    loaded_cell: Option<HawaiiSectorCell>,
    terrain: Option<SectorTerrain>,
    error: Option<String>,
}

#[derive(Default)]
struct RetailWorldMap {
    occupied_cells: Vec<HawaiiSectorCell>,
}

impl RetailWorldMap {
    fn configure(&mut self, game_dir: &Path) {
        let root = game_dir
            .join("Euro")
            .join("Bnk")
            .join("Level")
            .join("Hawai");
        self.occupied_cells.clear();

        for area_y in 0..HAWAII_AREA_ROWS {
            for area_x in 0..HAWAII_AREA_COLUMNS {
                for sector_y in 0..HAWAII_SECTOR_ROWS {
                    for sector_x in 0..HAWAII_SECTOR_COLUMNS {
                        let Some(cell) = HawaiiSectorCell::new(area_x, area_y, sector_x, sector_y)
                        else {
                            continue;
                        };
                        let (center_x, center_z) = cell.world_center();
                        if HawaiiSectorCell::from_world_position(center_x, center_z) != Some(cell) {
                            continue;
                        }
                        if root.join(cell.bank_relative_path()).is_file() {
                            self.occupied_cells.push(cell);
                        }
                    }
                }
            }
        }
    }
}

impl RetailGroundSafety {
    fn new() -> Self {
        Self {
            hawaii_root: None,
            loaded_cell: None,
            terrain: None,
            error: None,
        }
    }

    fn configure(&mut self, game_dir: &Path) {
        self.hawaii_root = Some(
            game_dir
                .join("Euro")
                .join("Bnk")
                .join("Level")
                .join("Hawai"),
        );
        self.loaded_cell = None;
        self.terrain = None;
        self.error = None;
    }

    fn clamp_position(&mut self, desired: [f32; 3]) -> Result<[f32; 3], String> {
        let cell =
            HawaiiSectorCell::from_world_position(desired[0], desired[2]).ok_or_else(|| {
                format!(
                    "camera is outside the addressable Hawaii world at X {:.1}, Z {:.1}",
                    desired[0], desired[2]
                )
            })?;

        if self.loaded_cell != Some(cell) {
            let root = self
                .hawaii_root
                .as_ref()
                .ok_or_else(|| "retail game directory is not configured".to_owned())?;
            let path = root.join(cell.bank_relative_path());
            let bytes = fs::read(&path)
                .map_err(|error| format!("failed to read {}: {error}", path.display()))?;
            let terrain = SectorTerrain::parse_bank(&bytes)
                .map_err(|error| format!("failed to parse {}: {error}", path.display()))?;
            self.loaded_cell = Some(cell);
            self.terrain = Some(terrain);
        }

        let terrain = self
            .terrain
            .as_ref()
            .ok_or_else(|| "sector terrain cache is empty".to_owned())?;
        let (origin_x, origin_z) = cell.world_origin();
        let u = (desired[0] - origin_x as f32) / terrain.world_width;
        let v = (desired[2] - origin_z as f32) / terrain.world_depth;
        if !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&v) {
            return Err(format!(
                "camera X {:.1}, Z {:.1} is outside parsed sector {:?}",
                desired[0], desired[2], cell
            ));
        }
        let ground_height = terrain
            .sample_height_uv(u, v)
            .ok_or_else(|| "sector heightmap could not be sampled".to_owned())?;

        let mut clamped = desired;
        clamped[1] = clamped[1].max(ground_height + RETAIL_CAMERA_GROUND_CLEARANCE);
        self.error = None;
        Ok(clamped)
    }
}

pub struct RetailEngineState {
    child: Option<Child>,
    pid: Option<u32>,
    phase: RetailEnginePhase,
    last_exit: Option<String>,
    last_error: Option<String>,
    visible: bool,
    owned_proxy: Option<OwnedProxy>,
    camera_control: RetailCameraControl,
    camera_control_file: Option<File>,
    camera_control_path: Option<PathBuf>,
    ground_safety: RetailGroundSafety,
    world_map: RetailWorldMap,
    #[cfg(target_os = "windows")]
    embedded: Option<platform::EmbeddedWindow>,
}

impl RetailEngineState {
    pub fn new() -> Self {
        Self {
            child: None,
            pid: None,
            phase: RetailEnginePhase::Stopped,
            last_exit: None,
            last_error: None,
            visible: false,
            owned_proxy: None,
            camera_control: RetailCameraControl::sandbox_overlook(),
            camera_control_file: None,
            camera_control_path: None,
            ground_safety: RetailGroundSafety::new(),
            world_map: RetailWorldMap::default(),
            #[cfg(target_os = "windows")]
            embedded: None,
        }
    }

    pub fn is_active(&self) -> bool {
        self.child.is_some()
    }

    pub fn is_embedded(&self) -> bool {
        #[cfg(target_os = "windows")]
        {
            self.embedded.is_some()
        }
        #[cfg(not(target_os = "windows"))]
        {
            false
        }
    }

    pub fn pid(&self) -> Option<u32> {
        self.pid
    }

    pub fn camera_move_speed(&self) -> f32 {
        self.camera_control.move_speed
    }

    pub fn camera_position(&self) -> [f32; 3] {
        self.camera_control.position
    }

    pub fn camera_yaw(&self) -> f32 {
        self.camera_control.yaw
    }

    pub fn minimap_cells(&self) -> &[HawaiiSectorCell] {
        &self.world_map.occupied_cells
    }

    pub fn teleport_camera(&mut self, world_x: f32, world_z: f32) -> Result<(), String> {
        if !self.is_active() {
            return Err("Retail TDU is not running".to_owned());
        }

        let desired = [world_x, self.camera_control.position[1], world_z];
        match self.ground_safety.clamp_position(desired) {
            Ok(position) => {
                self.camera_control.position = position;
                self.publish_camera_control()
            }
            Err(error) => {
                self.ground_safety.error = Some(error.clone());
                Err(error)
            }
        }
    }

    pub fn ground_safety_error(&self) -> Option<&str> {
        self.ground_safety.error.as_deref()
    }

    pub fn set_camera_move_speed(&mut self, speed: f32) {
        let speed = speed.clamp(1.0, 2_000.0);
        if (self.camera_control.move_speed - speed).abs() < f32::EPSILON {
            return;
        }
        self.camera_control.move_speed = speed;
        let _ = self.publish_camera_control();
    }

    pub fn reset_camera(&mut self) {
        let sequence = self.camera_control.sequence;
        self.camera_control = RetailCameraControl::sandbox_overlook();
        self.camera_control.sequence = sequence;
        let _ = self.publish_camera_control();
    }

    pub fn update_camera_input(
        &mut self,
        delta_seconds: f32,
        strafe: f32,
        vertical: f32,
        forward_amount: f32,
        look_delta: [f32; 2],
        fast: bool,
    ) {
        if !self.is_active() {
            return;
        }

        let previous_position = self.camera_control.position;
        let mut changed = false;
        let mut moved = false;
        if look_delta != [0.0, 0.0] {
            self.camera_control.yaw += look_delta[0] * 0.003;
            self.camera_control.pitch =
                (self.camera_control.pitch - look_delta[1] * 0.003).clamp(-1.553_343, 1.553_343);
            changed = true;
        }

        if strafe != 0.0 || vertical != 0.0 || forward_amount != 0.0 {
            let yaw = self.camera_control.yaw;
            let pitch = self.camera_control.pitch;
            let cos_pitch = pitch.cos();
            let forward = [yaw.sin() * cos_pitch, pitch.sin(), -yaw.cos() * cos_pitch];
            let right = [yaw.cos(), 0.0, yaw.sin()];
            let length = (strafe * strafe + vertical * vertical + forward_amount * forward_amount)
                .sqrt()
                .max(1.0);
            let scale = self.camera_control.move_speed
                * if fast { 4.0 } else { 1.0 }
                * delta_seconds.clamp(0.0, 0.1)
                / length;
            for (axis, position) in self.camera_control.position.iter_mut().enumerate() {
                let up = if axis == 1 { 1.0 } else { 0.0 };
                *position +=
                    (right[axis] * strafe + up * vertical + forward[axis] * forward_amount) * scale;
            }
            moved = true;
            changed = true;
        }

        if moved {
            match self
                .ground_safety
                .clamp_position(self.camera_control.position)
            {
                Ok(position) => self.camera_control.position = position,
                Err(error) => {
                    self.camera_control.position = previous_position;
                    self.ground_safety.error = Some(error);
                }
            }
        }

        if changed {
            let _ = self.publish_camera_control();
        }
    }

    pub fn status_text(&self) -> String {
        let phase = match self.phase {
            RetailEnginePhase::Stopped => "stopped",
            RetailEnginePhase::Launching => "launching",
            RetailEnginePhase::Running => "running; waiting for native window",
            RetailEnginePhase::Embedded => "running; DWM preview composed",
            RetailEnginePhase::CloseRequested => "close requested",
            RetailEnginePhase::Exited => "exited",
        };

        match (&self.last_exit, self.pid) {
            (Some(exit), _) if self.phase == RetailEnginePhase::Exited => {
                format!("{phase}: {exit}")
            }
            (_, Some(pid)) if self.is_active() => format!("{phase} (pid {pid})"),
            _ => phase.to_owned(),
        }
    }

    pub fn error_text(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    pub fn start(&mut self) {
        self.poll_child();
        if self.child.is_some() {
            return;
        }

        self.last_error = None;
        self.last_exit = None;
        self.cleanup_camera_control();
        self.cleanup_runtime_proxy();
        if self.owned_proxy.is_some() || self.camera_control_path.is_some() {
            return;
        }
        if let Err(error) = assert_idle_game() {
            self.last_error = Some(error);
            return;
        }
        let executable = match resolve_game_executable() {
            Ok(path) => path,
            Err(error) => {
                self.last_error = Some(error);
                return;
            }
        };
        let Some(game_dir) = executable.parent() else {
            self.last_error = Some(format!(
                "retail executable has no parent directory: {}",
                executable.display()
            ));
            return;
        };
        if !suntdu_runtime::verified_retail_executable(&executable) {
            self.last_error = Some("Retail Engine requires the verified local retail 1.66A executable".to_owned());
            return;
        }
        self.ground_safety.configure(game_dir);
        self.world_map.configure(game_dir);

        if let Err(error) = prepare_runtime_proxy(game_dir, &mut self.owned_proxy) {
            self.last_error = Some(error);
            self.cleanup_runtime_proxy();
            return;
        }
        let camera_control_path = match self.prepare_camera_control() {
            Ok(path) => path,
            Err(error) => {
                self.last_error = Some(error);
                self.cleanup_camera_control();
                self.cleanup_runtime_proxy();
                return;
            }
        };
        if let Err(error) = assert_idle_game() {
            self.last_error = Some(error);
            self.cleanup_camera_control();
            self.cleanup_runtime_proxy();
            return;
        }
        match Command::new(&executable)
            .arg("-w")
            .env_remove("SUNTDU_ROAD_DETAIL_PROOF")
            .env_remove("SUNTDU_ROAD_ZONE_OBSERVE")
            .env_remove("SUNTDU_ROAD_ZONE_LOG_NAME")
            .env_remove("SUNTDU_D3D9_ALLOC_PROBE")
            .env_remove("SUNTDU_D3D9_UPLOAD_PROBE")
            .env_remove("SUNTDU_D3D9_BIND_PROBE")
            .env_remove("SUNTDU_BACKBUFFER_WIDTH")
            .env_remove("SUNTDU_BACKBUFFER_HEIGHT")
            .env("SUNTDU_RETAIL_WORLD_VIEWER", "1")
            .env(retail_control::ENV_PATH, &camera_control_path)
            .current_dir(game_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(child) => {
                self.pid = Some(child.id());
                self.child = Some(child);
                self.phase = RetailEnginePhase::Launching;
            }
            Err(error) => {
                self.last_error =
                    Some(format!("failed to start {}: {error}", executable.display()));
                self.cleanup_camera_control();
                self.cleanup_runtime_proxy();
            }
        }
    }

    pub fn request_close(&mut self) {
        self.poll_child();
        if self.child.is_none() {
            return;
        }

        #[cfg(target_os = "windows")]
        {
            let result = if let Some(pid) = self.pid {
                let window = self.embedded.as_ref()
                    .map(|embedded| embedded.game_hwnd())
                    .filter(|&hwnd| platform::is_process_window(hwnd, pid));
                window.map(Ok).unwrap_or_else(|| platform::find_process_window(pid))
                    .and_then(|hwnd| platform::request_close(hwnd, pid))
            } else {
                Err("retail process has no PID".to_owned())
            };

            match result {
                Ok(()) => {
                    self.last_error = None;
                    self.phase = RetailEnginePhase::CloseRequested;
                }
                Err(error) => self.last_error = Some(error),
            }
        }

        #[cfg(not(target_os = "windows"))]
        {
            self.last_error = Some("Retail Engine window control is Windows-only".to_owned());
        }
    }

    pub fn force_stop(&mut self) {
        self.last_error = None;
        self.poll_child();
        #[cfg(target_os = "windows")]
        self.detach_window();

        let Some(mut child) = self.child.take() else {
            self.phase = RetailEnginePhase::Stopped;
            self.pid = None;
            self.cleanup_camera_control();
            self.cleanup_runtime_proxy();
            return;
        };

        let pid = child.id();
        match child.kill().and_then(|_| child.wait()) {
            Ok(_) => {
                self.last_exit = Some(format!("forced stop of pid {pid}"));
                self.phase = RetailEnginePhase::Exited;
                self.pid = None;
                self.cleanup_camera_control();
                self.cleanup_runtime_proxy();
            }
            Err(error) => {
                self.last_error = Some(format!("failed to force-stop pid {pid}: {error}"));
                self.child = Some(child);
            }
        }
    }

    pub fn set_visible(&mut self, visible: bool) {
        if self.visible == visible {
            return;
        }
        self.visible = visible;

        #[cfg(target_os = "windows")]
        if let Some(embedded) = self.embedded.as_mut()
            && let Err(error) = embedded.set_visible(visible)
        {
            self.last_error = Some(error);
        }
    }

    pub fn update_host(&mut self, rect: HostRect) {
        self.poll_child();
        if self.child.is_none() {
            return;
        }

        let source_ready = self.source_ready();

        #[cfg(target_os = "windows")]
        {
            if self
                .embedded
                .as_ref()
                .is_some_and(|window| !self.pid.is_some_and(|pid| platform::is_process_window(window.game_hwnd(), pid)))
            {
                self.embedded = None;
            }

            if self.embedded.is_none() {
                let result = (|| {
                    let viewer_hwnd = platform::find_process_window(std::process::id())?;
                    let pid = self.pid.ok_or_else(|| "retail process has no PID".to_owned())?;
                    let game_hwnd = platform::find_process_window(pid)?;
                    platform::EmbeddedWindow::attach(viewer_hwnd, game_hwnd, pid)
                })();

                match result {
                    Ok(mut window) => {
                        if let Err(error) = window.update(rect, self.visible, source_ready) {
                            self.last_error = Some(error);
                        } else {
                            self.embedded = Some(window);
                            self.phase = RetailEnginePhase::Embedded;
                            self.last_error = None;
                        }
                    }
                    Err(error) => {
                        if self.phase == RetailEnginePhase::Launching {
                            self.phase = RetailEnginePhase::Running;
                        }
                        if !error.contains("no visible top-level window") {
                            self.last_error = Some(error);
                        }
                    }
                }
            } else if let Some(embedded) = self.embedded.as_mut()
                && let Err(error) = embedded.update(rect, self.visible, source_ready)
            {
                self.last_error = Some(error);
            }
        }

        #[cfg(not(target_os = "windows"))]
        {
            let _ = rect;
            self.last_error = Some("Retail Engine window composition is Windows-only".to_owned());
        }
    }

    fn prepare_camera_control(&mut self) -> Result<PathBuf, String> {
        self.cleanup_camera_control();
        if self.camera_control_path.is_some() {
            return Err("previous retail camera control cleanup is unresolved".to_owned());
        }
        let path = unique_temp_path("suntdu-retail-camera", ".bin");
        let mut file = OpenOptions::new()
            .create_new(true)
            .read(true)
            .write(true)
            .open(&path)
            .map_err(|error| format!("failed to create retail camera control file: {error}"))?;
        self.camera_control_path = Some(path.clone());
        file.set_len(retail_control::FILE_BYTE_LEN as u64)
            .map_err(|error| format!("failed to size retail camera control file: {error}"))?;

        self.camera_control = RetailCameraControl::sandbox_overlook();
        write_camera_control(&mut file, self.camera_control)
            .map_err(|error| format!("failed to initialize retail camera control: {error}"))?;

        self.camera_control_file = Some(file);
        Ok(path)
    }

    fn source_ready(&mut self) -> bool {
        let Some(file) = self.camera_control_file.as_mut() else {
            return false;
        };
        let mut bytes = [0u8; 4];
        file.seek(SeekFrom::Start(retail_control::STATUS_OFFSET))
            .and_then(|_| file.read_exact(&mut bytes))
            .is_ok()
            && u32::from_le_bytes(bytes) & retail_control::STATUS_RENDER_READY != 0
    }

    fn publish_camera_control(&mut self) -> Result<(), String> {
        let Some(file) = self.camera_control_file.as_mut() else {
            if self.child.is_none() { return Ok(()); }
            let error = "retail camera control file is not open".to_owned();
            self.last_error = Some(error.clone());
            return Err(error);
        };
        self.camera_control.sequence = self.camera_control.sequence.wrapping_add(1).max(1);
        let result = write_camera_control(file, self.camera_control)
            .map_err(|error| format!("failed to publish retail camera control: {error}"));
        if let Err(error) = &result {
            self.last_error = Some(error.clone());
        }
        result
    }

    fn note_cleanup_error(&mut self, error: String) {
        self.last_error = Some(match self.last_error.take() {
            Some(previous) => format!("{previous}; {error}"),
            None => error,
        });
    }

    fn cleanup_camera_control(&mut self) {
        self.camera_control_file = None;
        if let Some(path) = self.camera_control_path.as_ref() {
            match fs::remove_file(path) {
                Ok(()) => self.camera_control_path = None,
                Err(error) if error.kind() == io::ErrorKind::NotFound => self.camera_control_path = None,
                Err(error) => self.note_cleanup_error(format!("failed to remove retail camera control {}: {error}", path.display())),
            }
        }
    }

    fn poll_child(&mut self) {
        let Some(child) = self.child.as_mut() else {
            return;
        };

        match child.try_wait() {
            Ok(Some(exit_status)) => {
                let exited_before_embed = matches!(
                    self.phase,
                    RetailEnginePhase::Launching | RetailEnginePhase::Running
                );
                #[cfg(target_os = "windows")]
                self.detach_window();
                self.child = None;
                self.pid = None;
                self.last_exit = Some(exit_status.to_string());
                self.phase = RetailEnginePhase::Exited;
                if exited_before_embed {
                    self.last_error = Some(
                        "Retail TDU exited before its window could be composed. Close any unrelated TestDriveUnlimited.exe process and retry."
                            .to_owned(),
                    );
                }
                self.cleanup_camera_control();
                self.cleanup_runtime_proxy();
            }
            Ok(None) => {
                if self.phase == RetailEnginePhase::Launching {
                    self.phase = RetailEnginePhase::Running;
                }
            }
            Err(error) => {
                self.last_error = Some(format!("failed to query retail process: {error}"));
            }
        }
    }

    fn cleanup_runtime_proxy(&mut self) {
        let Some(proxy) = self.owned_proxy.as_ref() else {
            return;
        };
        if let Err(error) = assert_idle_game() {
            self.note_cleanup_error(error);
            return;
        }
        match proxy.remove_verified() {
            Ok(()) => self.owned_proxy = None,
            Err(error) => self.note_cleanup_error(error),
        }
    }

    #[cfg(target_os = "windows")]
    fn detach_window(&mut self) {
        if let Some(mut embedded) = self.embedded.take() {
            embedded.detach();
        }
    }
}

impl Drop for RetailEngineState {
    fn drop(&mut self) {
        if self.child.is_none() {
            #[cfg(target_os = "windows")]
            self.detach_window();
            self.cleanup_camera_control();
            self.cleanup_runtime_proxy();
            return;
        }

        self.request_close();

        for _ in 0..10 {
            let exited = match self.child.as_mut() {
                Some(child) => matches!(child.try_wait(), Ok(Some(_))),
                None => true,
            };
            if exited {
                self.child = None;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }

        #[cfg(target_os = "windows")]
        self.detach_window();

        if let Some(mut child) = self.child.take() {
            let exited = match child.try_wait() {
                Ok(Some(_)) => true,
                _ => child.kill().and_then(|_| child.wait()).is_ok(),
            };
            if !exited {
                eprintln!("Retail TDU exit could not be verified; preserving runtime proxy and camera control file for recovery");
                return;
            }
        }
        self.pid = None;
        self.cleanup_camera_control();
        self.cleanup_runtime_proxy();
    }
}

fn unique_temp_path(prefix: &str, suffix: &str) -> PathBuf {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static COUNTER: AtomicUsize = AtomicUsize::new(0);
    let epoch = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default().as_nanos();
    std::env::temp_dir().join(format!("{prefix}-{}-{epoch}-{}{suffix}",
        std::process::id(), COUNTER.fetch_add(1, Ordering::Relaxed)))
}

fn write_camera_control(file: &mut File, control: RetailCameraControl) -> io::Result<()> {
    let bytes = control.encode();
    // Invalidate the trailing generation before writing the body. Only publish
    // the new trailing generation after the complete body has been written.
    let tail = (retail_control::BYTE_LEN - 4) as u64;
    file.seek(SeekFrom::Start(tail))?;
    file.write_all(&0u32.to_le_bytes())?;
    file.seek(SeekFrom::Start(0))?;
    file.write_all(&bytes[..retail_control::BYTE_LEN - 4])?;
    file.write_all(&bytes[retail_control::BYTE_LEN - 4..])?;
    file.flush()
}

#[derive(Debug)]
struct OwnedProxy {
    path: PathBuf,
    // None denotes unresolved content, never authorization to delete by path.
    expected_bytes: Option<Vec<u8>>,
}

impl OwnedProxy {
    fn remove_verified(&self) -> Result<(), String> {
        match fs::read(&self.path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(format!("failed to verify temporary proxy {}: {error}", self.path.display())),
            Ok(actual) if self.expected_bytes.as_ref() == Some(&actual) => (),
            Ok(_) => return Err(format!("temporary proxy {} changed or its content is unverified; preserved", self.path.display())),
        }
        match fs::remove_file(&self.path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(format!("failed to remove temporary runtime proxy {}: {error}", self.path.display())),
        }
    }
}

fn install_proxy_bytes(target: &Path, bytes: Vec<u8>, owner: &mut Option<OwnedProxy>) -> Result<(), String> {
    if owner.is_some() {
        return Err("previous runtime proxy ownership is unresolved".to_owned());
    }
    let mut options = OpenOptions::new();
    options.create_new(true).read(true).write(true);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // Exclude writes/replacement during initial publication and readback.
        options.share_mode(1);
    }
    let mut file = options.open(target)
        .map_err(|error| format!("failed to exclusively create temporary proxy {}: {error}", target.display()))?;
    *owner = Some(OwnedProxy { path: target.to_owned(), expected_bytes: None });
    let result = file.write_all(&bytes).and_then(|_| file.sync_all());
    let mut actual = Vec::new();
    let readback = file.seek(SeekFrom::Start(0)).and_then(|_| file.read_to_end(&mut actual));
    if readback.is_ok() {
        owner.as_mut().unwrap().expected_bytes = Some(actual.clone());
    }
    result.map_err(|error| format!("failed to publish temporary proxy {}: {error}", target.display()))?;
    readback.map_err(|error| format!("failed to read temporary proxy {}: {error}", target.display()))?;
    if actual != bytes {
        return Err(format!("temporary proxy {} readback differs from the build", target.display()));
    }
    Ok(())
}

fn assert_idle_game() -> Result<(), String> {
    #[cfg(target_os = "windows")]
    { platform::assert_idle_game() }
    #[cfg(not(target_os = "windows"))]
    { Err("Retail Engine startup is Windows-only".to_owned()) }
}

fn prepare_runtime_proxy(game_dir: &Path, owner: &mut Option<OwnedProxy>) -> Result<(), String> {
    let workspace_root = game_dir.parent().ok_or_else(|| {
        format!(
            "game directory has no workspace parent: {}",
            game_dir.display()
        )
    })?;
    let proxy_source = workspace_root
        .join("target")
        .join("i686-pc-windows-msvc")
        .join("debug")
        .join("suntdu_d3d9_probe.dll");
    let proxy_target = game_dir.join("d3d9.dll");

    if proxy_target.exists() {
        return Err(format!(
            "refusing to overwrite existing {}. Remove or relocate it before starting Retail Engine.",
            proxy_target.display()
        ));
    }

    let output = Command::new("cargo")
        .args([
            "build",
            "--target",
            "i686-pc-windows-msvc",
            "-p",
            "suntdu-d3d9-probe",
        ])
        .current_dir(workspace_root)
        .output()
        .map_err(|error| format!("failed to build x86 retail runtime proxy: {error}"))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let detail = if stderr.trim().is_empty() {
            stdout.trim()
        } else {
            stderr.trim()
        };
        return Err(format!(
            "failed to build x86 retail runtime proxy ({}): {}",
            output.status, detail
        ));
    }

    if !proxy_source.is_file() {
        return Err(format!(
            "x86 runtime proxy build succeeded but {} was not produced",
            proxy_source.display()
        ));
    }

    assert_idle_game()?;
    let bytes = fs::read(&proxy_source)
        .map_err(|error| format!("failed to read runtime proxy build {}: {error}", proxy_source.display()))?;
    install_proxy_bytes(&proxy_target, bytes, owner)
}

fn resolve_game_executable() -> Result<PathBuf, String> {
    let relative = Path::new("game").join("TestDriveUnlimited.exe");
    let mut candidates = Vec::new();

    if let Ok(current_dir) = std::env::current_dir() {
        candidates.push(current_dir.join(&relative));
    }

    if let Ok(current_exe) = std::env::current_exe() {
        if let Some(debug_or_release) = current_exe.parent()
            && let Some(target_dir) = debug_or_release.parent()
            && let Some(workspace_root) = target_dir.parent()
        {
            candidates.push(workspace_root.join(&relative));
        }
    }

    candidates.push(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(&relative),
    );

    for candidate in candidates {
        if candidate.is_file() {
            return candidate
                .canonicalize()
                .map_err(|error| format!("{}: {error}", candidate.display()));
        }
    }

    Err(
        "could not find game/TestDriveUnlimited.exe from the workspace or viewer executable"
            .to_owned(),
    )
}

#[cfg(target_os = "windows")]
mod platform {
    use super::HostRect;
    use std::ptr;
    use std::time::{Duration, Instant};

    use windows_sys::Win32::Foundation::{HWND, LPARAM, RECT};
    use windows_sys::Win32::Graphics::Dwm::{
        DWM_THUMBNAIL_PROPERTIES, DWM_TNP_OPACITY, DWM_TNP_RECTDESTINATION,
        DWM_TNP_SOURCECLIENTAREAONLY, DWM_TNP_VISIBLE, DwmRegisterThumbnail,
        DwmUnregisterThumbnail, DwmUpdateThumbnailProperties,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowThreadProcessId, IsWindow, IsWindowVisible, PostMessageW,
        SetForegroundWindow, WM_CLOSE,
    };

    pub struct EmbeddedWindow {
        viewer_hwnd: HWND,
        game_hwnd: HWND,
        game_pid: u32,
        thumbnail: isize,
        visible: bool,
        detached: bool,
        activation_stage: u8,
        activation_started: Instant,
    }

    impl EmbeddedWindow {
        pub fn attach(viewer_hwnd: HWND, game_hwnd: HWND, game_pid: u32) -> Result<Self, String> {
            if !is_process_window(game_hwnd, game_pid) {
                return Err("retail window is no longer owned by the child process".to_owned());
            }
            let mut thumbnail = 0isize;
            let hr = unsafe { DwmRegisterThumbnail(viewer_hwnd, game_hwnd, &mut thumbnail) };
            if hr < 0 {
                return Err(hresult_error("DwmRegisterThumbnail", hr));
            }
            if thumbnail == 0 {
                return Err("DwmRegisterThumbnail returned a null handle".to_owned());
            }

            unsafe {
                let _ = SetForegroundWindow(game_hwnd);
            }

            Ok(Self {
                viewer_hwnd,
                game_hwnd,
                game_pid,
                thumbnail,
                visible: false,
                detached: false,
                activation_stage: 0,
                activation_started: Instant::now(),
            })
        }

        fn advance_activation(&mut self, source_ready: bool) {
            match self.activation_stage {
                0 if source_ready => {
                    self.activation_stage = 1;
                    self.activation_started = Instant::now();
                }
                1 if self.activation_started.elapsed() >= Duration::from_millis(3_000) => {
                    unsafe {
                        let _ = SetForegroundWindow(self.viewer_hwnd);
                    }
                    self.activation_stage = 2;
                }
                _ => {}
            }
        }

        pub fn game_hwnd(&self) -> HWND {
            self.game_hwnd
        }

        pub fn update(
            &mut self,
            rect: HostRect,
            visible: bool,
            source_ready: bool,
        ) -> Result<(), String> {
            if !is_window(self.viewer_hwnd) {
                return Err("viewer window is no longer valid".to_owned());
            }
            if !is_process_window(self.game_hwnd, self.game_pid) {
                return Err("retail window is no longer owned by the child process".to_owned());
            }

            self.advance_activation(source_ready);

            let properties = DWM_THUMBNAIL_PROPERTIES {
                dwFlags: DWM_TNP_RECTDESTINATION
                    | DWM_TNP_VISIBLE
                    | DWM_TNP_OPACITY
                    | DWM_TNP_SOURCECLIENTAREAONLY,
                rcDestination: RECT {
                    left: rect.x,
                    top: rect.y,
                    right: rect.x.saturating_add(rect.width),
                    bottom: rect.y.saturating_add(rect.height),
                },
                rcSource: RECT {
                    left: 0,
                    top: 0,
                    right: 0,
                    bottom: 0,
                },
                opacity: 255,
                fVisible: if visible { 1 } else { 0 },
                fSourceClientAreaOnly: 1,
            };
            let hr = unsafe { DwmUpdateThumbnailProperties(self.thumbnail, &properties) };
            if hr < 0 {
                return Err(hresult_error("DwmUpdateThumbnailProperties", hr));
            }
            self.visible = visible;
            Ok(())
        }

        pub fn set_visible(&mut self, visible: bool) -> Result<(), String> {
            if self.visible == visible {
                return Ok(());
            }

            let properties = DWM_THUMBNAIL_PROPERTIES {
                dwFlags: DWM_TNP_VISIBLE,
                rcDestination: RECT {
                    left: 0,
                    top: 0,
                    right: 0,
                    bottom: 0,
                },
                rcSource: RECT {
                    left: 0,
                    top: 0,
                    right: 0,
                    bottom: 0,
                },
                opacity: 255,
                fVisible: if visible { 1 } else { 0 },
                fSourceClientAreaOnly: 1,
            };
            let hr = unsafe { DwmUpdateThumbnailProperties(self.thumbnail, &properties) };
            if hr < 0 {
                return Err(hresult_error("DwmUpdateThumbnailProperties(visible)", hr));
            }
            self.visible = visible;
            Ok(())
        }

        pub fn detach(&mut self) {
            if self.detached {
                return;
            }
            if self.thumbnail != 0 {
                unsafe {
                    let _ = DwmUnregisterThumbnail(self.thumbnail);
                }
                self.thumbnail = 0;
            }
            self.detached = true;
        }
    }

    impl Drop for EmbeddedWindow {
        fn drop(&mut self) {
            self.detach();
        }
    }

    struct FindWindowContext {
        pid: u32,
        hwnd: HWND,
    }

    unsafe extern "system" fn enum_windows_callback(hwnd: HWND, lparam: LPARAM) -> i32 {
        let context = unsafe { &mut *(lparam as *mut FindWindowContext) };
        if unsafe { IsWindowVisible(hwnd) } == 0 {
            return 1;
        }

        let mut window_pid = 0u32;
        unsafe { GetWindowThreadProcessId(hwnd, &mut window_pid) };
        if window_pid == context.pid {
            context.hwnd = hwnd;
            return 0;
        }
        1
    }

    pub fn find_process_window(pid: u32) -> Result<HWND, String> {
        let mut context = FindWindowContext {
            pid,
            hwnd: ptr::null_mut(),
        };
        unsafe {
            EnumWindows(
                Some(enum_windows_callback),
                &mut context as *mut FindWindowContext as LPARAM,
            );
        }

        if context.hwnd.is_null() {
            Err(format!("process {pid} has no visible top-level window yet"))
        } else {
            Ok(context.hwnd)
        }
    }

    pub fn request_close(hwnd: HWND, pid: u32) -> Result<(), String> {
        if !is_process_window(hwnd, pid) {
            return Err("retail window is no longer owned by the child process".to_owned());
        }
        if unsafe { PostMessageW(hwnd, WM_CLOSE, 0, 0) } == 0 {
            return Err("failed to post WM_CLOSE to the retail window".to_owned());
        }
        Ok(())
    }

    pub fn is_window(hwnd: HWND) -> bool {
        !hwnd.is_null() && unsafe { IsWindow(hwnd) } != 0
    }

    pub fn is_process_window(hwnd: HWND, pid: u32) -> bool {
        if !is_window(hwnd) { return false; }
        let mut actual = 0;
        (unsafe { GetWindowThreadProcessId(hwnd, &mut actual) }) != 0 && actual == pid
    }

    // Toolhelp process entries identify a pre-existing game by executable name;
    // failure to enumerate is not proof that the game is idle.
    #[repr(C)]
    struct ProcessEntry32W {
        size: u32,
        usage: u32,
        pid: u32,
        heap: usize,
        module: u32,
        threads: u32,
        parent_pid: u32,
        priority: i32,
        flags: u32,
        exe_file: [u16; 260],
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> *mut std::ffi::c_void;
        fn Process32FirstW(snapshot: *mut std::ffi::c_void, entry: *mut ProcessEntry32W) -> i32;
        fn Process32NextW(snapshot: *mut std::ffi::c_void, entry: *mut ProcessEntry32W) -> i32;
        fn CloseHandle(handle: *mut std::ffi::c_void) -> i32;
        fn GetLastError() -> u32;
    }

    pub fn assert_idle_game() -> Result<(), String> {
        let snapshot = unsafe { CreateToolhelp32Snapshot(2, 0) };
        if snapshot as isize == -1 || snapshot.is_null() {
            return Err(format!("failed to enumerate processes: {}", std::io::Error::last_os_error()));
        }
        let mut entry: ProcessEntry32W = unsafe { std::mem::zeroed() };
        entry.size = std::mem::size_of::<ProcessEntry32W>() as u32;
        let mut ok = unsafe { Process32FirstW(snapshot, &mut entry) };
        let mut result = Ok(());
        loop {
            if ok == 0 {
                let error = unsafe { GetLastError() };
                if error != 18 {
                    result = Err(format!("failed to enumerate processes: {}", std::io::Error::from_raw_os_error(error as i32)));
                }
                break;
            }
            let len = entry.exe_file.iter().position(|&c| c == 0).unwrap_or(entry.exe_file.len());
            if String::from_utf16_lossy(&entry.exe_file[..len]).eq_ignore_ascii_case("TestDriveUnlimited.exe") {
                result = Err("Close the existing Test Drive Unlimited normally before starting Retail Engine. No process was stopped.".to_owned());
                break;
            }
            ok = unsafe { Process32NextW(snapshot, &mut entry) };
        }
        let _ = unsafe { CloseHandle(snapshot) };
        result
    }

    fn hresult_error(operation: &str, hr: i32) -> String {
        format!("{operation} failed with HRESULT 0x{:08X}", hr as u32)
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proxy_publication_never_clobbers_and_cleanup_preserves_changed_file() {
        let path = unique_temp_path("suntdu-proxy-test", ".dll");
        let mut owner = None;
        fs::write(&path, b"existing").unwrap();
        assert!(install_proxy_bytes(&path, b"new".to_vec(), &mut owner).is_err());
        assert!(owner.is_none());
        assert_eq!(fs::read(&path).unwrap(), b"existing");
        fs::remove_file(&path).unwrap();

        install_proxy_bytes(&path, b"ours".to_vec(), &mut owner).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"ours");
        fs::write(&path, b"changed").unwrap();
        assert!(owner.as_ref().unwrap().remove_verified().is_err());
        assert_eq!(fs::read(&path).unwrap(), b"changed");
        fs::write(&path, b"ours").unwrap();
        owner.as_ref().unwrap().remove_verified().unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn camera_publication_keeps_status_word_and_sequence() {
        let path = unique_temp_path("suntdu-camera-test", ".bin");
        let mut file = OpenOptions::new().create_new(true).read(true).write(true).open(&path).unwrap();
        file.set_len(retail_control::FILE_BYTE_LEN as u64).unwrap();
        file.seek(SeekFrom::Start(retail_control::STATUS_OFFSET)).unwrap();
        file.write_all(&retail_control::STATUS_RENDER_READY.to_le_bytes()).unwrap();
        let mut control = RetailCameraControl::sandbox_overlook();
        control.sequence = 42;
        write_camera_control(&mut file, control).unwrap();
        file.seek(SeekFrom::Start(0)).unwrap();
        let mut bytes = [0; retail_control::BYTE_LEN];
        file.read_exact(&mut bytes).unwrap();
        assert_eq!(RetailCameraControl::decode(&bytes), Some(control));
        let mut status = [0; 4];
        file.read_exact(&mut status).unwrap();
        assert_eq!(u32::from_le_bytes(status), retail_control::STATUS_RENDER_READY);
        drop(file);
        fs::remove_file(path).unwrap();
    }
}
