#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU32, Ordering};

use orkai::update::sha256_hex;

const SCRIPT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/site-next/install.sh");
const ASSET_X86_64: &str = "octo-server-linux-x86_64";
const ASSET_AARCH64: &str = "octo-server-linux-aarch64";
const FIRST: &str = "#!/bin/sh\necho 'octo 1.0.0'\n";
const SECOND: &str = "#!/bin/sh\necho 'octo 2.0.0'\n";

static FIXTURES: AtomicU32 = AtomicU32::new(0);

struct Machine {
    dir: PathBuf,
}

impl Drop for Machine {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn executable(path: &Path, body: &str) {
    std::fs::write(path, body).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

impl Machine {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!(
            "octo-install-e2e-{}-{}",
            std::process::id(),
            FIXTURES.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        for folder in ["fakes", "release", "home"] {
            std::fs::create_dir_all(dir.join(folder)).unwrap();
        }
        let fakes = dir.join("fakes");
        executable(
            &fakes.join("uname"),
            "#!/bin/sh\nif [ \"$1\" = -m ]; then echo \"${FAKE_MACHINE:-x86_64}\"; else echo \"${FAKE_SYSTEM:-Linux}\"; fi\n",
        );
        executable(
            &fakes.join("id"),
            "#!/bin/sh\nif [ \"$1\" = -u ]; then echo \"${FAKE_UID:-1000}\"; else echo tester; fi\n",
        );
        executable(
            &fakes.join("systemctl"),
            "#!/bin/sh\necho \"systemctl $*\" >> \"$CALLS\"\ncase \"$*\" in *show-environment*) [ -z \"${NO_SYSTEMD:-}\" ] ;; *) true ;; esac\n",
        );
        executable(&fakes.join("loginctl"), "#!/bin/sh\necho \"loginctl $*\" >> \"$CALLS\"\n");
        let machine = Self { dir };
        machine.publish(FIRST);
        machine
    }

    fn publish(&self, binary: &str) {
        let release = self.dir.join("release");
        for asset in [ASSET_X86_64, ASSET_AARCH64] {
            std::fs::write(release.join(asset), binary).unwrap();
        }
        let hash = sha256_hex(binary.as_bytes());
        std::fs::write(release.join("SHA256SUMS"), format!("{hash}  {ASSET_X86_64}\n{hash}  {ASSET_AARCH64}\n"))
            .unwrap();
    }

    fn home(&self) -> PathBuf {
        self.dir.join("home")
    }

    fn bin(&self) -> PathBuf {
        self.home().join(".local/bin/octo")
    }

    fn unit(&self) -> PathBuf {
        self.home().join(".config/systemd/user/octo.service")
    }

    fn calls(&self) -> String {
        std::fs::read_to_string(self.dir.join("calls")).unwrap_or_default()
    }

    fn command(&self, args: &[&str]) -> Command {
        let path = format!("{}:{}", self.dir.join("fakes").display(), std::env::var("PATH").unwrap());
        let mut command = Command::new("sh");
        command
            .arg(SCRIPT)
            .args(args)
            .env_clear()
            .env("PATH", path)
            .env("HOME", self.home())
            .env("TMPDIR", &self.dir)
            .env("CALLS", self.dir.join("calls"))
            .env("OCTO_RELEASE_URL", format!("file://{}", self.dir.join("release").display()));
        command
    }

    fn install(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn leftovers(machine: &Machine) -> Vec<String> {
    std::fs::read_dir(machine.dir.as_path())
        .unwrap()
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter(|name| name.starts_with("octo-install."))
        .collect()
}

#[test]
fn installs_the_verified_binary_and_keeps_a_user_service_running() {
    let machine = Machine::new();
    let output = machine.install(&[]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(std::fs::read_to_string(machine.bin()).unwrap(), FIRST);
    assert_eq!(std::fs::metadata(machine.bin()).unwrap().permissions().mode() & 0o111, 0o111);
    let unit = std::fs::read_to_string(machine.unit()).unwrap();
    assert!(unit.contains(&format!("ExecStart=/bin/sh -lc 'exec \"{}\" serve'", machine.bin().display())), "{unit}");
    assert!(unit.contains("Restart=on-failure"), "{unit}");
    assert!(unit.contains("KillMode=process"), "{unit}");
    assert!(unit.contains("WantedBy=default.target"), "{unit}");
    let calls = machine.calls();
    assert!(calls.contains("systemctl --user enable octo.service"), "{calls}");
    assert!(calls.contains("systemctl --user restart octo.service"), "{calls}");
    assert!(calls.contains("loginctl enable-linger tester"), "{calls}");
    let said = stdout(&output);
    assert!(said.contains("octo pwa"), "{said}");
    assert!(said.contains("device add-server"), "{said}");
    assert!(leftovers(&machine).is_empty());
}

#[test]
fn a_download_that_does_not_match_its_checksum_installs_nothing() {
    let machine = Machine::new();
    let bad = "0".repeat(64);
    std::fs::write(machine.dir.join("release/SHA256SUMS"), format!("{bad}  {ASSET_X86_64}\n{bad}  {ASSET_AARCH64}\n"))
        .unwrap();
    let output = machine.install(&[]);
    assert!(!output.status.success());
    assert!(stderr(&output).contains("does not match"), "{}", stderr(&output));
    assert!(!machine.home().join(".local").exists());
    assert!(!machine.unit().exists());
    assert_eq!(machine.calls(), "");
    assert!(leftovers(&machine).is_empty());
}

#[test]
fn a_release_without_the_checksum_of_the_asset_installs_nothing() {
    let machine = Machine::new();
    std::fs::write(machine.dir.join("release/SHA256SUMS"), format!("{}  Octo.exe\n", "a".repeat(64))).unwrap();
    let output = machine.install(&[]);
    assert!(!output.status.success());
    assert!(stderr(&output).contains("no valid checksum"), "{}", stderr(&output));
    assert!(!machine.bin().exists());
}

#[test]
fn a_binary_that_does_not_run_installs_nothing() {
    let machine = Machine::new();
    machine.publish("not a program");
    let output = machine.install(&[]);
    assert!(!output.status.success());
    assert!(stderr(&output).contains("does not run"), "{}", stderr(&output));
    assert!(!machine.bin().exists());
}

#[test]
fn running_it_again_upgrades_in_place_and_restarts_the_service() {
    let machine = Machine::new();
    assert!(machine.install(&[]).status.success());
    machine.publish(SECOND);
    let output = machine.install(&[]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(std::fs::read_to_string(machine.bin()).unwrap(), SECOND);
    assert_eq!(machine.calls().matches("systemctl --user restart octo.service").count(), 2);
    let entries = std::fs::read_dir(machine.home().join(".local/bin")).unwrap().count();
    assert_eq!(entries, 1);
}

#[test]
fn the_arm_server_is_picked_on_an_arm_machine() {
    let machine = Machine::new();
    std::fs::write(machine.dir.join("release").join(ASSET_X86_64), "broken").unwrap();
    let output = machine.command(&[]).env("FAKE_MACHINE", "aarch64").output().unwrap();
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(stdout(&output).contains(ASSET_AARCH64));
    assert_eq!(std::fs::read_to_string(machine.bin()).unwrap(), FIRST);
}

#[test]
fn root_gets_a_system_service_and_a_system_wide_binary() {
    let machine = Machine::new();
    let system = machine.dir.join("system");
    let output = machine
        .command(&[])
        .env("FAKE_UID", "0")
        .env("OCTO_BIN_DIR", system.join("bin"))
        .env("OCTO_UNIT_DIR", system.join("units"))
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(system.join("bin/octo").exists());
    let unit = std::fs::read_to_string(system.join("units/octo.service")).unwrap();
    assert!(unit.contains("WantedBy=multi-user.target"), "{unit}");
    assert!(unit.contains(&format!("Environment=HOME={}", machine.home().display())), "{unit}");
    let calls = machine.calls();
    assert!(calls.contains("systemctl enable octo.service"), "{calls}");
    assert!(!calls.contains("--user"), "{calls}");
    assert!(!calls.contains("loginctl"), "{calls}");
}

#[test]
fn without_systemd_it_installs_and_says_how_to_run_the_server() {
    let machine = Machine::new();
    let output = machine.command(&[]).env("NO_SYSTEMD", "1").output().unwrap();
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(machine.bin().exists());
    assert!(!machine.unit().exists());
    let said = stdout(&output);
    assert!(said.contains("nohup") && said.contains("serve"), "{said}");
}

#[test]
fn no_service_only_installs_the_program() {
    let machine = Machine::new();
    let output = machine.install(&["--no-service"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(machine.bin().exists());
    assert!(!machine.unit().exists());
    assert_eq!(machine.calls(), "");
}

#[test]
fn uninstall_removes_the_service_and_the_program_but_keeps_the_data() {
    let machine = Machine::new();
    assert!(machine.install(&[]).status.success());
    let data = machine.home().join(".octo");
    std::fs::create_dir_all(&data).unwrap();
    let output = machine.install(&["--uninstall"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(!machine.bin().exists());
    assert!(!machine.unit().exists());
    assert!(data.exists());
    assert!(machine.calls().contains("systemctl --user disable --now octo.service"));
    assert!(stdout(&output).contains(".local/share/Octo"), "{}", stdout(&output));
    assert!(!stdout(&output).contains("~/.octo"), "{}", stdout(&output));
}

#[test]
fn systems_without_a_server_build_are_refused_with_a_clear_message() {
    let machine = Machine::new();
    let mac = machine.command(&[]).env("FAKE_SYSTEM", "Darwin").output().unwrap();
    assert!(!mac.status.success());
    assert!(stderr(&mac).contains("no macOS build"), "{}", stderr(&mac));
    let odd = machine.command(&[]).env("FAKE_MACHINE", "riscv64").output().unwrap();
    assert!(!odd.status.success());
    assert!(stderr(&odd).contains("unsupported processor"), "{}", stderr(&odd));
    assert!(!machine.bin().exists());
}

#[test]
fn a_release_address_that_is_not_https_is_refused() {
    let machine = Machine::new();
    let output = machine.command(&[]).env("OCTO_RELEASE_URL", "http://example.test/releases").output().unwrap();
    assert!(!output.status.success());
    assert!(stderr(&output).contains("must be https"), "{}", stderr(&output));
    assert!(!machine.bin().exists());
}

#[test]
fn a_version_without_the_server_is_refused_before_anything_is_downloaded() {
    let machine = Machine::new();
    for version in ["0.2.62", "v0.2.9", "0.1.99", "0.2.62-rc1"] {
        let output = machine.command(&[]).env_remove("OCTO_RELEASE_URL").env("OCTO_VERSION", version).output().unwrap();
        assert!(!output.status.success(), "{version}");
        assert!(stderr(&output).contains("0.2.63 or newer"), "{version}: {}", stderr(&output));
        assert!(!machine.bin().exists());
    }
    let garbled = machine.command(&[]).env_remove("OCTO_RELEASE_URL").env("OCTO_VERSION", "latest").output().unwrap();
    assert!(!garbled.status.success());
    assert!(stderr(&garbled).contains("must look like"), "{}", stderr(&garbled));
}

#[test]
fn unknown_options_are_refused() {
    let machine = Machine::new();
    let output = machine.install(&["--bogus"]);
    assert!(!output.status.success());
    assert!(stderr(&output).contains("unknown option"), "{}", stderr(&output));
}
