//! Windows driver check and reinstall for the PD200X (USB VID 352F, PID 0104).
//! Uses only what Windows ships: PowerShell PnP cmdlets and pnputil. Runs off the UI thread.

use std::os::windows::process::CommandExt;
use std::process::Command;
use std::sync::mpsc::{self, Receiver};

use cpal::traits::{DeviceTrait, HostTrait};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const HW_ID: &str = "VID_352F&PID_0104";

#[derive(Clone, Debug, PartialEq)]
pub struct Dev {
    pub name: String,
    pub class: String,
    pub ok: bool,
    pub provider: String,
    pub version: String,
    pub id: String,
}

#[derive(Clone, Debug)]
pub struct Report {
    pub devices: Vec<Dev>,
    /// Windows uses the PD200X as the default recording device.
    pub default_input: bool,
    /// Maono Link's virtual "Maono AI Microphone" is installed.
    pub maono_ai: bool,
}

impl Report {
    pub fn has(&self, class: &str) -> bool {
        self.devices.iter().any(|d| d.class.eq_ignore_ascii_case(class) && d.ok)
    }
    /// The composite USB device; removing it with /subtree takes audio and HID with it.
    pub fn root_id(&self) -> Option<&str> {
        self.devices.iter().map(|d| d.id.as_str()).find(|id| id.starts_with("USB\\") && !id.contains("&MI_"))
    }
}

pub enum Job<T> {
    Idle,
    Running(Receiver<Result<T, String>>),
    Done(Result<T, String>),
}

impl<T> Job<T> {
    pub fn running(&self) -> bool {
        matches!(self, Job::Running(_))
    }
    /// Moves a finished result in; call every frame.
    pub fn poll(&mut self) {
        if let Job::Running(rx) = self {
            match rx.try_recv() {
                Ok(r) => *self = Job::Done(r),
                Err(mpsc::TryRecvError::Disconnected) => *self = Job::Done(Err("проверка прервалась".into())),
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
    }
}

fn spawn<T: Send + 'static>(ctx: eframe::egui::Context, f: impl FnOnce() -> Result<T, String> + Send + 'static) -> Job<T> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
        ctx.request_repaint();
    });
    Job::Running(rx)
}

fn powershell(script: &str) -> Result<String, String> {
    let out = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", script])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("не удалось запустить PowerShell: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

const CHECK_PS: &str = r#"
[Console]::OutputEncoding = [Text.Encoding]::UTF8
$ErrorActionPreference = 'SilentlyContinue'
$list = foreach ($x in (Get-PnpDevice -PresentOnly | Where-Object { $_.InstanceId -like '*VID_352F&PID_0104*' })) {
  $p = Get-PnpDeviceProperty -InstanceId $x.InstanceId -KeyName 'DEVPKEY_Device_DriverProvider','DEVPKEY_Device_DriverVersion'
  [pscustomobject]@{
    name = [string]$x.FriendlyName; class = [string]$x.Class; status = [string]$x.Status; id = [string]$x.InstanceId
    provider = [string]($p | Where-Object KeyName -eq 'DEVPKEY_Device_DriverProvider').Data
    version = [string]($p | Where-Object KeyName -eq 'DEVPKEY_Device_DriverVersion').Data
  }
}
$ai = [bool](Get-PnpDevice -Class AudioEndpoint -PresentOnly | Where-Object FriendlyName -like '*Maono AI*')
[pscustomobject]@{ devices = @($list); maono_ai = $ai } | ConvertTo-Json -Depth 3 -Compress
"#;

pub fn parse(json: &str) -> Result<(Vec<Dev>, bool), String> {
    let v: serde_json::Value = serde_json::from_str(json.trim()).map_err(|e| format!("непонятный ответ Windows: {e}"))?;
    let s = |d: &serde_json::Value, k: &str| d[k].as_str().unwrap_or("").to_string();
    let devices = v["devices"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|d| Dev { name: s(d, "name"), class: s(d, "class"), ok: d["status"] == "OK", provider: s(d, "provider"), version: s(d, "version"), id: s(d, "id") })
                .collect()
        })
        .unwrap_or_default();
    Ok((devices, v["maono_ai"].as_bool().unwrap_or(false)))
}

pub fn check(ctx: eframe::egui::Context) -> Job<Report> {
    spawn(ctx, || {
        let (devices, maono_ai) = parse(&powershell(CHECK_PS)?)?;
        let default_input = cpal::default_host()
            .default_input_device()
            .and_then(|d| d.description().ok())
            .is_some_and(|n| n.to_string().contains("PD200X"));
        Ok(Report { devices, default_input, maono_ai })
    })
}

/// Removes the mic from Windows and lets it be found again, so Windows reinstalls its
/// standard drivers. Needs administrator rights: Windows asks once (UAC).
pub fn reinstall(ctx: eframe::egui::Context, root_id: String) -> Job<()> {
    spawn(ctx, move || {
        if !root_id.contains(HW_ID) || root_id.contains('\'') {
            return Err("неожиданный идентификатор устройства".into());
        }
        let inner = format!("pnputil /remove-device '{root_id}' /subtree; Start-Sleep -Seconds 2; pnputil /scan-devices");
        let script = format!(
            "Start-Process -FilePath powershell -Verb RunAs -Wait -WindowStyle Hidden -ArgumentList '-NoProfile','-Command',\"{}\"",
            inner.replace('"', "`\"")
        );
        powershell(&script).map(|_| ()).map_err(|e| if e.contains("canceled") || e.contains("отмен") { "вы отменили запрос прав администратора".into() } else { e })
    })
}

/// Windows' sound settings, where the default recording device is chosen.
pub fn open_sound_settings() {
    let _ = Command::new("explorer.exe").arg("ms-settings:sound").spawn();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_windows_answer_and_finds_the_usb_root() {
        let json = r#"{"devices":[
            {"name":"PD200X Podcast Microphone","class":"MEDIA","status":"OK","id":"USB\\VID_352F&PID_0104&MI_00\\7&1","provider":"Microsoft","version":"10.0.26100.1"},
            {"name":"Составное USB устройство","class":"USB","status":"OK","id":"USB\\VID_352F&PID_0104\\5&2","provider":"Microsoft","version":"10.0.26100.1"},
            {"name":"HID","class":"HIDClass","status":"Error","id":"HID\\VID_352F&PID_0104&MI_03\\8&3","provider":"","version":""}
        ],"maono_ai":true}"#;
        let (devices, ai) = parse(json).unwrap();
        assert!(ai);
        let r = Report { devices, default_input: false, maono_ai: ai };
        assert!(r.has("media"));
        assert!(!r.has("HIDClass"), "a device with an error does not count");
        assert_eq!(r.root_id(), Some("USB\\VID_352F&PID_0104\\5&2"));
        assert!(parse(r#"{"devices":[],"maono_ai":false}"#).unwrap().0.is_empty());
    }
}
