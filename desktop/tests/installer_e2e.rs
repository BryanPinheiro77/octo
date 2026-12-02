#![cfg(windows)]

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus};
use std::ptr::null_mut;
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use orkai::util::now_ms;

const SCRIPT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../installer/octo.iss");
const SIGN_SCRIPT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../installer/sign.ps1");
const SIGN_TOOL: &str = "/Socto=$p";
const SETUP_NAME: &str = "Octo-setup.exe";
const APP_NAME: &str = "Octo";
const APP_PUBLISHER: &str = "OctoAI";
const APP_COPYRIGHT: &str = "Copyright (c) 2026 Lucas Marujo";
const APP_EXE: &str = "Octo.exe";
const SHORTCUT: &str = r"Microsoft\Windows\Start Menu\Programs\Octo.lnk";
const ISCC_ENV: &str = "ORKAI_ISCC";
const DEFAULT_ISCC: &str = r"C:\Program Files (x86)\Inno Setup 6\ISCC.exe";
const UNINSTALL_KEY: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{4790510D-69A3-4053-BB86-2D7AEA02DAAC}_is1";
const AGENTS_HOST: &str = "__agents";
const OLD_SETUP_PREFIX: &str = "Octo.exe.old-setup-";
const LOG_CLOSED: &str = "Log closed.";
const HKEY_CURRENT_USER: isize = 0x8000_0001_u32 as i32 as isize;
const RRF_RT_REG_SZ: u32 = 0x2;
const RRF_RT_REG_EXPAND_SZ: u32 = 0x4;
const RRF_NOEXPAND: u32 = 0x1000_0000;
const FIXED_SIGNATURE: u32 = 0xFEEF_04BD;
const TIMEOUT: Duration = Duration::from_secs(120);
const STARTUP: Duration = Duration::from_secs(2);
static INSTALLS: Mutex<()> = Mutex::new(());
static CERTIFICATES: Mutex<()> = Mutex::new(());
static SETUP: OnceLock<PathBuf> = OnceLock::new();

#[link(name = "advapi32")]
unsafe extern "system" {
    fn RegGetValueW(
        key: isize,
        subkey: *const u16,
        value: *const u16,
        flags: u32,
        kind: *mut u32,
        data: *mut u8,
        size: *mut u32,
    ) -> i32;
}

#[link(name = "version")]
unsafe extern "system" {
    fn GetFileVersionInfoSizeW(file: *const u16, handle: *mut u32) -> u32;
    fn GetFileVersionInfoW(file: *const u16, handle: u32, size: u32, data: *mut u8) -> i32;
    fn VerQueryValueW(block: *const u8, sub_block: *const u16, buffer: *mut *mut u8, size: *mut u32) -> i32;
}

fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain([0]).collect()
}

fn registry_string(subkey: &str, value: &str) -> Option<String> {
    let (subkey, value) = (wide(subkey), wide(value));
    let flags = RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ | RRF_NOEXPAND;
    let mut size = 0u32;
    let status = unsafe {
        RegGetValueW(HKEY_CURRENT_USER, subkey.as_ptr(), value.as_ptr(), flags, null_mut(), null_mut(), &mut size)
    };
    if status != 0 {
        return None;
    }
    let mut data = vec![0u16; usize::try_from(size).unwrap().div_ceil(2)];
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            value.as_ptr(),
            flags,
            null_mut(),
            data.as_mut_ptr().cast(),
            &mut size,
        )
    };
    assert_eq!(status, 0);
    data.truncate(usize::try_from(size).unwrap() / 2);
    Some(String::from_utf16_lossy(&data).trim_end_matches('\0').to_string())
}

struct VersionInfo {
    block: Vec<u32>,
}

impl VersionInfo {
    fn of(file: &Path) -> Self {
        let path = wide(file);
        let size = unsafe { GetFileVersionInfoSizeW(path.as_ptr(), null_mut()) };
        assert!(size > 0, "{} has no version resource", file.display());
        let mut block = vec![0u32; usize::try_from(size).unwrap().div_ceil(4)];
        assert_ne!(unsafe { GetFileVersionInfoW(path.as_ptr(), 0, size, block.as_mut_ptr().cast()) }, 0);
        Self { block }
    }

    fn query(&self, sub_block: &str) -> Option<(*const u8, usize)> {
        let sub_block = wide(sub_block);
        let mut value = null_mut();
        let mut size = 0u32;
        let found = unsafe { VerQueryValueW(self.block.as_ptr().cast(), sub_block.as_ptr(), &mut value, &mut size) };
        (found != 0 && size > 0).then(|| (value.cast_const(), usize::try_from(size).unwrap()))
    }

    fn string(&self, name: &str) -> Option<String> {
        let (translation, _) = self.query(r"\VarFileInfo\Translation")?;
        let [language, codepage] = unsafe { std::ptr::read_unaligned(translation.cast::<[u16; 2]>()) };
        let (text, chars) = self.query(&format!(r"\StringFileInfo\{language:04X}{codepage:04X}\{name}"))?;
        let text = unsafe { std::slice::from_raw_parts(text.cast::<u16>(), chars) };
        Some(String::from_utf16_lossy(text).trim_end_matches(['\0', ' ']).to_string())
    }

    fn fixed_product_version(&self) -> [u16; 4] {
        let (fixed, size) = self.query(r"\").expect("no VS_FIXEDFILEINFO");
        assert!(size >= 24);
        let fixed = unsafe { std::ptr::read_unaligned(fixed.cast::<[u32; 6]>()) };
        assert_eq!(fixed[0], FIXED_SIGNATURE);
        let [high, low] = [fixed[4], fixed[5]];
        [high >> 16, high & 0xFFFF, low >> 16, low & 0xFFFF].map(|part| u16::try_from(part).unwrap())
    }
}

fn package_version() -> [u16; 4] {
    [env!("CARGO_PKG_VERSION_MAJOR"), env!("CARGO_PKG_VERSION_MINOR"), env!("CARGO_PKG_VERSION_PATCH"), "0"]
        .map(|part| part.parse().unwrap())
}

fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(started.elapsed() < TIMEOUT, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn run(program: &Path, args: &[&str]) -> ExitStatus {
    let mut child = Command::new(program).args(args).spawn().unwrap();
    let mut status = None;
    wait_until(&program.display().to_string(), || {
        status = child.try_wait().unwrap();
        status.is_some()
    });
    status.unwrap()
}

fn compile_setup(binary: &Path, out: &Path, thumbprint: Option<&str>) -> Result<PathBuf, String> {
    let iscc = std::env::var_os(ISCC_ENV).map_or_else(|| PathBuf::from(DEFAULT_ISCC), PathBuf::from);
    let mut command = Command::new(&iscc);
    command.arg("/Q").arg(format!("/DBinary={}", binary.display())).arg(format!("/O{}", out.display()));
    if let Some(thumbprint) = thumbprint {
        command.arg(SIGN_TOOL).arg(format!("/DThumbprint={thumbprint}"));
    }
    let output = command
        .arg(SCRIPT)
        .output()
        .unwrap_or_else(|err| panic!("{}: {err}; install Inno Setup 6 or set {ISCC_ENV}", iscc.display()));
    let log = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    if output.status.success() { Ok(out.join(SETUP_NAME)) } else { Err(log) }
}

fn setup() -> &'static Path {
    SETUP.get_or_init(|| {
        let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("octo-installer");
        compile_setup(Path::new(env!("CARGO_BIN_EXE_octo")), &out, None)
            .unwrap_or_else(|log| panic!("ISCC failed:\n{log}"))
    })
}

fn powershell(script: &str) -> String {
    let output = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .env_remove("PSModulePath")
        .output()
        .unwrap();
    assert!(output.status.success(), "powershell failed:\n{}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

fn sign(file: &Path, thumbprint: &str) -> ExitStatus {
    Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File", SIGN_SCRIPT])
        .args(["-Thumbprint", thumbprint, "-Path"])
        .arg(file)
        .status()
        .unwrap()
}

#[derive(Debug, PartialEq, Eq)]
struct Signature {
    signer: String,
    timestamped: bool,
}

fn signature(file: &Path) -> Option<Signature> {
    let script = format!(
        "$s = Get-AuthenticodeSignature -LiteralPath '{}'; if ($s.SignerCertificate) {{ \"$($s.SignerCertificate.Thumbprint) $([bool]$s.TimeStamperCertificate)\" }}",
        file.display()
    );
    let output = powershell(&script);
    let (signer, timestamped) = output.split_once(' ')?;
    Some(Signature { signer: signer.to_string(), timestamped: timestamped == "True" })
}

struct Certificate {
    thumbprint: String,
    _serial: MutexGuard<'static, ()>,
}

impl Certificate {
    fn new() -> Self {
        let serial = CERTIFICATES.lock().unwrap_or_else(PoisonError::into_inner);
        let thumbprint = powershell(
            r"(New-SelfSignedCertificate -Type CodeSigningCert -Subject 'CN=Octo signing test' -CertStoreLocation Cert:\CurrentUser\My).Thumbprint",
        );
        assert_eq!(thumbprint.len(), 40, "unexpected thumbprint {thumbprint:?}");
        Self { thumbprint, _serial: serial }
    }

    fn signature(&self) -> Option<Signature> {
        Some(Signature { signer: self.thumbprint.clone(), timestamped: true })
    }
}

impl Drop for Certificate {
    fn drop(&mut self) {
        let _ = powershell(&format!(r"Remove-Item Cert:\CurrentUser\My\{}", self.thumbprint));
    }
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("{tag}-{}-{}", std::process::id(), now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn app(&self) -> PathBuf {
        let app = self.0.join(APP_EXE);
        std::fs::copy(env!("CARGO_BIN_EXE_octo"), &app).unwrap();
        app
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn start_menu_shortcut() -> PathBuf {
    PathBuf::from(std::env::var_os("APPDATA").expect("APPDATA is not set")).join(SHORTCUT)
}

fn file_names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .map(|entries| entries.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    names.sort();
    names
}

struct Install {
    dir: PathBuf,
    _serial: MutexGuard<'static, ()>,
}

impl Install {
    fn new(tag: &str) -> Self {
        let serial = INSTALLS.lock().unwrap_or_else(PoisonError::into_inner);
        let dir = std::env::temp_dir().join(format!("octo-installer-{tag}-{}-{}", std::process::id(), now_ms()));
        Self { dir, _serial: serial }
    }

    fn exe(&self) -> PathBuf {
        self.dir.join(APP_EXE)
    }

    fn uninstaller(&self) -> PathBuf {
        self.dir.join("unins000.exe")
    }

    fn uninstall_log(&self) -> PathBuf {
        self.dir.with_extension("uninstall.log")
    }

    fn install(&self) {
        self.install_from(setup());
    }

    fn install_from(&self, setup: &Path) {
        let log = self.dir.with_extension("log");
        let (dir, log_arg) = (format!("/DIR={}", self.dir.display()), format!("/LOG={}", log.display()));
        let status = run(setup, &["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", &dir, &log_arg]);
        let log = std::fs::read_to_string(&log).unwrap_or_default();
        assert!(status.success(), "setup exited with {status}:\n{log}");
    }

    fn uninstall(&self) {
        let log = self.uninstall_log();
        let log_arg = format!("/LOG={}", log.display());
        let status = run(&self.uninstaller(), &["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", &log_arg]);
        assert!(status.success(), "uninstaller exited with {status}");
        wait_until("the uninstaller", || {
            std::fs::read_to_string(&log).is_ok_and(|log| log.contains(LOG_CLOSED))
                && registry_string(UNINSTALL_KEY, "DisplayName").is_none()
                && !self.uninstaller().exists()
        });
    }
}

impl Drop for Install {
    fn drop(&mut self) {
        if self.uninstaller().exists() {
            let _ = Command::new(self.uninstaller()).args(["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART"]).status();
            std::thread::sleep(Duration::from_secs(2));
        }
        let _ = std::fs::remove_dir_all(&self.dir);
        let _ = std::fs::remove_file(self.dir.with_extension("log"));
        let _ = std::fs::remove_file(self.uninstall_log());
    }
}

struct RunningOcto {
    child: Child,
    home: PathBuf,
}

impl RunningOcto {
    fn start(exe: &Path) -> Self {
        let home = std::env::temp_dir().join(format!("octo-installer-home-{}-{}", std::process::id(), now_ms()));
        let child =
            Command::new(exe).arg(AGENTS_HOST).env("ORKAI_HOME", &home).env("ORKAI_NO_UPDATE", "1").spawn().unwrap();
        let mut octo = Self { child, home };
        std::thread::sleep(STARTUP);
        assert!(octo.running(), "Octo exited right after starting");
        octo
    }

    fn running(&mut self) -> bool {
        self.child.try_wait().unwrap().is_none()
    }
}

impl Drop for RunningOcto {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

#[test]
fn the_windows_app_carries_its_name_version_publisher_and_copyright() {
    let info = VersionInfo::of(Path::new(env!("CARGO_BIN_EXE_octo")));
    assert_eq!(info.string("ProductName").as_deref(), Some(APP_NAME));
    assert_eq!(info.string("FileDescription").as_deref(), Some(APP_NAME));
    assert_eq!(info.string("CompanyName").as_deref(), Some(APP_PUBLISHER));
    assert_eq!(info.string("LegalCopyright").as_deref(), Some(APP_COPYRIGHT));
    assert_eq!(info.string("ProductVersion").as_deref(), Some(env!("CARGO_PKG_VERSION")));
    assert_eq!(info.string("FileVersion").as_deref(), Some(env!("CARGO_PKG_VERSION")));
    assert_eq!(info.fixed_product_version(), package_version());
}

#[test]
#[ignore = "needs Inno Setup's ISCC; CI runs it with --ignored"]
fn the_installer_carries_the_same_name_version_publisher_and_copyright_as_the_app() {
    let info = VersionInfo::of(setup());
    assert_eq!(info.string("ProductName").as_deref(), Some(APP_NAME));
    assert_eq!(info.string("CompanyName").as_deref(), Some(APP_PUBLISHER));
    assert_eq!(info.string("LegalCopyright").as_deref(), Some(APP_COPYRIGHT));
    assert_eq!(info.string("ProductVersion").as_deref(), Some(env!("CARGO_PKG_VERSION")));
    assert_eq!(info.fixed_product_version(), package_version());
}

#[test]
#[ignore = "needs Inno Setup's ISCC; CI runs it with --ignored"]
fn without_a_certificate_the_app_and_the_installer_come_out_unsigned() {
    assert_eq!(signature(Path::new(env!("CARGO_BIN_EXE_octo"))), None);
    assert_eq!(signature(setup()), None);
}

#[test]
#[ignore = "adds a throwaway certificate to the user's store, needs ISCC and the timestamp server; CI runs it with --ignored"]
fn signs_the_app_and_the_installer_with_the_certificate_and_a_timestamp() {
    let certificate = Certificate::new();
    let dir = TempDir::new("octo-signed");
    let app = dir.app();

    assert!(sign(&app, &certificate.thumbprint).success());
    assert_eq!(signature(&app), certificate.signature());
    assert_eq!(VersionInfo::of(&app).string("ProductVersion").as_deref(), Some(env!("CARGO_PKG_VERSION")));

    let setup = compile_setup(&app, &dir.0, Some(&certificate.thumbprint)).unwrap_or_else(|log| panic!("{log}"));
    assert_eq!(signature(&setup), certificate.signature());

    let thumbprint = certificate.thumbprint.clone();
    drop(certificate);
    assert_eq!(powershell(&format!(r"Test-Path -LiteralPath Cert:\CurrentUser\My\{thumbprint}")), "False");
}

#[test]
#[ignore = "needs Inno Setup's ISCC; CI runs it with --ignored"]
fn a_certificate_that_is_not_in_the_store_signs_nothing_and_stops_the_installer() {
    let missing = "0".repeat(40);
    let dir = TempDir::new("octo-unknown-certificate");
    let app = dir.app();

    assert!(!sign(&app, &missing).success());
    assert_eq!(signature(&app), None);
    assert!(compile_setup(&app, &dir.0, Some(&missing)).is_err());
}

#[test]
#[ignore = "installs Octo for the current user (registry and Start menu); CI runs it with --ignored"]
fn the_signed_installer_installs_a_signed_app_and_uninstaller() {
    let certificate = Certificate::new();
    let dir = TempDir::new("octo-signed-install");
    let app = dir.app();
    assert!(sign(&app, &certificate.thumbprint).success());
    let setup = compile_setup(&app, &dir.0, Some(&certificate.thumbprint)).unwrap_or_else(|log| panic!("{log}"));

    let install = Install::new("signed");
    install.install_from(&setup);
    assert_eq!(signature(&install.exe()), certificate.signature());
    assert_eq!(signature(&install.uninstaller()), certificate.signature());

    install.uninstall();
    assert!(!install.dir.exists(), "{:?}", file_names(&install.dir));
}

#[test]
#[ignore = "installs Octo for the current user (registry and Start menu); CI runs it with --ignored"]
fn installs_for_the_user_with_a_start_menu_shortcut_and_uninstalls_without_a_trace() {
    let shortcut = start_menu_shortcut();
    let install = Install::new("start");
    install.install();

    assert_eq!(std::fs::read(install.exe()).unwrap(), std::fs::read(env!("CARGO_BIN_EXE_octo")).unwrap());
    assert_eq!(registry_string(UNINSTALL_KEY, "DisplayName").as_deref(), Some(APP_NAME));
    assert_eq!(registry_string(UNINSTALL_KEY, "Publisher").as_deref(), Some(APP_PUBLISHER));
    assert_eq!(registry_string(UNINSTALL_KEY, "DisplayVersion").as_deref(), Some(env!("CARGO_PKG_VERSION")));
    assert!(shortcut.exists(), "{} is missing", shortcut.display());

    install.install();
    assert!(install.exe().exists());
    assert!(
        file_names(&install.dir).iter().all(|name| !name.starts_with(OLD_SETUP_PREFIX)),
        "installing again over a closed Octo leaves nothing behind: {:?}",
        file_names(&install.dir)
    );

    install.uninstall();
    assert!(!shortcut.exists(), "{} survived the uninstall", shortcut.display());
    assert!(!install.dir.exists(), "{:?}", file_names(&install.dir));
}

#[test]
#[ignore = "installs Octo for the current user (registry and Start menu); CI runs it with --ignored"]
fn upgrades_while_octo_is_running_without_stopping_it() {
    let install = Install::new("open");
    install.install();
    let mut octo = RunningOcto::start(&install.exe());

    install.install();
    assert!(octo.running(), "the installer must not stop the running Octo");
    assert_eq!(std::fs::read(install.exe()).unwrap(), std::fs::read(env!("CARGO_BIN_EXE_octo")).unwrap());
    let old: Vec<String> = file_names(&install.dir).into_iter().filter(|n| n.starts_with(OLD_SETUP_PREFIX)).collect();
    assert_eq!(old.len(), 1, "the running Octo.exe is moved aside: {:?}", file_names(&install.dir));

    drop(octo);
    install.uninstall();
    assert!(!install.dir.exists(), "{:?}", file_names(&install.dir));
}
