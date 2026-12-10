use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fmt;
use std::fs;
use std::io;
use std::path::PathBuf;
use std::time::Duration;

use ring::aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use serde::{Deserialize, Serialize};

use crate::fsutil;
use crate::orchestrator::relay;
use crate::paths::{Home, create_private_dir};
use crate::util::random_bytes;

pub const SERVICE: &str = "Octo";
pub const BACKEND_ENV: &str = "ORKAI_VAULT";
pub const FILE_BACKEND: &str = "file";
pub const MAX_NAME_LEN: usize = 200;
const VAULT_DIR: &str = "vault";
const INDEX_FILE: &str = "index.json";
const SECRETS_FILE: &str = "secrets.enc";
const KEY_FILE: &str = "vault.key";
const LOCK_FILE: &str = "vault.lock";
const LOCK_WAIT: Duration = Duration::from_secs(5);
const KEY_LEN: usize = 32;
const TAG_LEN: usize = 16;
const AAD: &[u8] = b"octo-vault/1";
const PROBE_ACCOUNT: &str = "vault:probe";
const MASK: &str = "***";
const PART_PREFIX: &str = "octo-vault-parts/1:";
const OS_CHUNK_BYTES: usize = 1_000;
const MAX_PARTS: usize = 64;
const TOO_MANY_PARTS: &str = "the secret is too long to keep";

#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(MASK)
    }
}

impl fmt::Display for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(MASK)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backend {
    Os,
    File,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preference {
    Auto,
    File,
}

impl Preference {
    pub fn from_env_value(value: Option<&OsStr>) -> Self {
        match value.and_then(OsStr::to_str) {
            Some(text) if text.trim().eq_ignore_ascii_case(FILE_BACKEND) => Self::File,
            _ => Self::Auto,
        }
    }

    pub fn from_env() -> Self {
        Self::from_env_value(std::env::var_os(BACKEND_ENV).as_deref())
    }
}

pub fn connector_name(id: &str, kind: &str) -> String {
    format!("connector:{id}:{kind}")
}

pub fn webhook_name(bot: u64) -> String {
    format!("webhook:{bot}")
}

pub const TELEGRAM_TOKEN: &str = "telegram:token";

#[derive(Default, Serialize, Deserialize)]
struct Index {
    names: BTreeSet<String>,
}

enum Store {
    Os(OsStore),
    File(FileStore),
}

pub struct Vault {
    store: Store,
    dir: PathBuf,
    chunk: usize,
}

impl Vault {
    pub fn open(home: &Home) -> io::Result<Self> {
        Self::open_as(home, SERVICE, Preference::from_env())
    }

    pub fn open_as(home: &Home, service: &str, preference: Preference) -> io::Result<Self> {
        let probe = match preference {
            Preference::File => Err(unavailable("the file backend was requested")),
            Preference::Auto => OsStore::probe(service),
        };
        Self::choose(home, probe)
    }

    fn choose(home: &Home, probe: io::Result<OsStore>) -> io::Result<Self> {
        let dir = home.root().join(VAULT_DIR);
        create_private_dir(&dir)?;
        let store = match probe {
            Ok(os) => Store::Os(os),
            Err(err) if err.kind() == io::ErrorKind::Unsupported => {
                Store::File(FileStore { secrets: dir.join(SECRETS_FILE), key: home.root().join(KEY_FILE) })
            }
            Err(err) => return Err(err),
        };
        let chunk = match store {
            Store::Os(_) => OS_CHUNK_BYTES,
            Store::File(_) => usize::MAX,
        };
        Ok(Self { store, dir, chunk })
    }

    pub fn backend(&self) -> Backend {
        match self.store {
            Store::Os(_) => Backend::Os,
            Store::File(_) => Backend::File,
        }
    }

    pub fn set(&self, name: &str, secret: &Secret) -> io::Result<()> {
        check_name(name)?;
        let _guard = self.lock()?;
        let previous = self.part_count(name)?;
        let kept = match split(secret.expose(), self.chunk) {
            None => {
                self.raw_set(name, secret)?;
                0
            }
            Some(parts) => {
                if parts.len() > MAX_PARTS {
                    return Err(io::Error::new(io::ErrorKind::InvalidInput, TOO_MANY_PARTS));
                }
                for (number, part) in parts.iter().enumerate() {
                    self.raw_set(&part_name(name, number + 1), &Secret::new(part.as_str()))?;
                }
                self.raw_set(name, &Secret::new(format!("{PART_PREFIX}{}", parts.len())))?;
                parts.len()
            }
        };
        for number in kept + 1..=previous {
            self.raw_delete(&part_name(name, number))?;
        }
        let mut index = self.read_index()?;
        if index.names.insert(name.to_string()) {
            fsutil::write_json_atomic(&self.index_path(), &index)?;
        }
        Ok(())
    }

    pub fn get(&self, name: &str) -> io::Result<Option<Secret>> {
        check_name(name)?;
        match self.raw_get(name)? {
            Some(head) if parts_of(head.expose()).is_some() => {
                let _guard = self.lock()?;
                self.read_parts(name)
            }
            other => Ok(other),
        }
    }

    pub fn delete(&self, name: &str) -> io::Result<()> {
        check_name(name)?;
        let _guard = self.lock()?;
        let previous = self.part_count(name)?;
        self.raw_delete(name)?;
        for number in 1..=previous {
            self.raw_delete(&part_name(name, number))?;
        }
        let mut index = self.read_index()?;
        if index.names.remove(name) {
            fsutil::write_json_atomic(&self.index_path(), &index)?;
        }
        Ok(())
    }

    pub fn list_names(&self) -> io::Result<Vec<String>> {
        Ok(self.read_index()?.names.into_iter().collect())
    }

    fn raw_set(&self, name: &str, secret: &Secret) -> io::Result<()> {
        match &self.store {
            Store::Os(os) => os.set(name, secret),
            Store::File(file) => file.set(name, secret),
        }
    }

    fn raw_get(&self, name: &str) -> io::Result<Option<Secret>> {
        match &self.store {
            Store::Os(os) => os.get(name),
            Store::File(file) => file.get(name),
        }
    }

    fn raw_delete(&self, name: &str) -> io::Result<()> {
        match &self.store {
            Store::Os(os) => os.delete(name),
            Store::File(file) => file.delete(name),
        }
    }

    fn part_count(&self, name: &str) -> io::Result<usize> {
        Ok(self.raw_get(name)?.and_then(|head| parts_of(head.expose())).unwrap_or(0))
    }

    fn read_parts(&self, name: &str) -> io::Result<Option<Secret>> {
        let Some(head) = self.raw_get(name)? else { return Ok(None) };
        let Some(count) = parts_of(head.expose()) else { return Ok(Some(head)) };
        let mut whole = String::new();
        for number in 1..=count {
            let part = self.raw_get(&part_name(name, number))?.ok_or_else(corrupt_parts)?;
            whole.push_str(part.expose());
        }
        Ok(Some(Secret::new(whole)))
    }

    fn lock(&self) -> io::Result<relay::Presence> {
        relay::lock_for(&self.dir.join(LOCK_FILE), LOCK_WAIT)
    }

    fn index_path(&self) -> PathBuf {
        self.dir.join(INDEX_FILE)
    }

    fn read_index(&self) -> io::Result<Index> {
        Ok(fsutil::read_json_opt(&self.index_path())?.unwrap_or_default())
    }
}

fn part_name(name: &str, number: usize) -> String {
    format!("{name}#{number}")
}

fn parts_of(value: &str) -> Option<usize> {
    let count = value.strip_prefix(PART_PREFIX)?.parse::<usize>().ok()?;
    (1..=MAX_PARTS).contains(&count).then_some(count)
}

fn split(value: &str, chunk: usize) -> Option<Vec<String>> {
    if value.len() <= chunk && !value.starts_with(PART_PREFIX) {
        return None;
    }
    let mut parts = Vec::new();
    let mut current = String::new();
    for ch in value.chars() {
        if current.len() + ch.len_utf8() > chunk && !current.is_empty() {
            parts.push(std::mem::take(&mut current));
        }
        current.push(ch);
    }
    parts.push(current);
    Some(parts)
}

fn corrupt_parts() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "a part of the secret is missing")
}

fn check_name(name: &str) -> io::Result<()> {
    if name.is_empty() || name.len() > MAX_NAME_LEN || name.chars().any(char::is_control) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "the secret name is not valid"));
    }
    Ok(())
}

fn unavailable(reason: &str) -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, reason.to_string())
}

struct OsStore {
    service: String,
}

impl OsStore {
    fn probe(service: &str) -> io::Result<Self> {
        let store = Self { service: service.to_string() };
        match store.entry(PROBE_ACCOUNT)?.get_password() {
            Ok(_) | Err(keyring::Error::NoEntry) => Ok(store),
            Err(err) => Err(map_error(err)),
        }
    }

    fn entry(&self, name: &str) -> io::Result<keyring::Entry> {
        keyring::Entry::new(&self.service, name).map_err(map_error)
    }

    fn set(&self, name: &str, secret: &Secret) -> io::Result<()> {
        self.entry(name)?.set_password(secret.expose()).map_err(map_error)
    }

    fn get(&self, name: &str) -> io::Result<Option<Secret>> {
        match self.entry(name)?.get_password() {
            Ok(value) => Ok(Some(Secret::new(value))),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(err) => Err(map_error(err)),
        }
    }

    fn delete(&self, name: &str) -> io::Result<()> {
        match self.entry(name)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(err) => Err(map_error(err)),
        }
    }
}

fn map_error(err: keyring::Error) -> io::Error {
    match err {
        keyring::Error::NoDefaultStore | keyring::Error::PlatformFailure(_) | keyring::Error::NoStorageAccess(_) => {
            unavailable("the system secret store is not available")
        }
        keyring::Error::Invalid(..) | keyring::Error::NotSupportedByStore(_) => {
            unavailable("the system secret store is not supported")
        }
        _ => io::Error::other("the system secret store refused the request"),
    }
}

struct FileStore {
    secrets: PathBuf,
    key: PathBuf,
}

impl FileStore {
    fn set(&self, name: &str, secret: &Secret) -> io::Result<()> {
        let mut entries = self.load()?;
        entries.insert(name.to_string(), secret.expose().to_string());
        self.save(&entries)
    }

    fn get(&self, name: &str) -> io::Result<Option<Secret>> {
        Ok(self.load()?.remove(name).map(Secret::new))
    }

    fn delete(&self, name: &str) -> io::Result<()> {
        let mut entries = self.load()?;
        if entries.remove(name).is_some() {
            self.save(&entries)?;
        }
        Ok(())
    }

    fn load(&self) -> io::Result<BTreeMap<String, String>> {
        let mut data = match fs::read(&self.secrets) {
            Ok(data) => data,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
            Err(err) => return Err(err),
        };
        let key = self.read_key()?;
        if data.len() < NONCE_LEN + TAG_LEN {
            return Err(corrupt());
        }
        let (nonce, sealed) = data.split_at_mut(NONCE_LEN);
        let nonce = Nonce::try_assume_unique_for_key(nonce).map_err(|_| corrupt())?;
        let plain = key.open_in_place(nonce, Aad::from(AAD), sealed).map_err(|_| corrupt())?;
        serde_json::from_slice(plain).map_err(|_| corrupt())
    }

    fn save(&self, entries: &BTreeMap<String, String>) -> io::Result<()> {
        let key = match self.read_key() {
            Ok(key) => key,
            Err(err) if err.kind() == io::ErrorKind::NotFound && !self.secrets.exists() => self.create_key()?,
            Err(err) => return Err(err),
        };
        let nonce_bytes = random_bytes::<NONCE_LEN>()?;
        let mut sealed = serde_json::to_vec(entries).map_err(io::Error::other)?;
        key.seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce_bytes), Aad::from(AAD), &mut sealed)
            .map_err(|_| io::Error::other("the vault could not be encrypted"))?;
        let mut data = nonce_bytes.to_vec();
        data.extend_from_slice(&sealed);
        fsutil::write_atomic(&self.secrets, &data)
    }

    fn read_key(&self) -> io::Result<LessSafeKey> {
        let bytes = fs::read(&self.key)?;
        build_key(&bytes)
    }

    fn create_key(&self) -> io::Result<LessSafeKey> {
        let bytes = random_bytes::<KEY_LEN>()?;
        fsutil::write_atomic(&self.key, &bytes)?;
        build_key(&bytes)
    }
}

fn build_key(bytes: &[u8]) -> io::Result<LessSafeKey> {
    let key = UnboundKey::new(&AES_256_GCM, bytes)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "the vault key is not valid"))?;
    Ok(LessSafeKey::new(key))
}

fn corrupt() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "the vault file could not be decrypted")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::now_ms;

    fn temp_home(tag: &str) -> Home {
        let dir = std::env::temp_dir().join(format!("orkai-vault-{tag}-{}-{}", std::process::id(), now_ms()));
        let home = Home::at(&dir);
        home.ensure().unwrap();
        home
    }

    fn key_path(home: &Home) -> PathBuf {
        home.root().join(KEY_FILE)
    }

    fn secrets_path(home: &Home) -> PathBuf {
        home.root().join(VAULT_DIR).join(SECRETS_FILE)
    }

    fn file_vault(home: &Home) -> Vault {
        Vault::open_as(home, "OctoTest", Preference::File).unwrap()
    }

    #[test]
    fn file_backend_sets_gets_replaces_and_deletes() {
        let home = temp_home("crud");
        let vault = file_vault(&home);
        assert_eq!(vault.backend(), Backend::File);
        assert_eq!(vault.get("connector:github:token").unwrap(), None);
        vault.set("connector:github:token", &Secret::new("one")).unwrap();
        assert_eq!(vault.get("connector:github:token").unwrap().unwrap().expose(), "one");
        vault.set("connector:github:token", &Secret::new("two")).unwrap();
        assert_eq!(vault.get("connector:github:token").unwrap().unwrap().expose(), "two");
        vault.delete("connector:github:token").unwrap();
        assert_eq!(vault.get("connector:github:token").unwrap(), None);
        vault.delete("connector:github:token").unwrap();
    }

    #[test]
    fn values_survive_reopening_the_vault() {
        let home = temp_home("reopen");
        file_vault(&home).set("a", &Secret::new("kept")).unwrap();
        assert_eq!(file_vault(&home).get("a").unwrap().unwrap().expose(), "kept");
    }

    #[test]
    fn list_names_follows_sets_and_deletes_without_values() {
        let home = temp_home("index");
        let vault = file_vault(&home);
        vault.set(&connector_name("notion", "token"), &Secret::new("sekret-value")).unwrap();
        vault.set(&connector_name("db", "password"), &Secret::new("another-value")).unwrap();
        vault.set(&connector_name("db", "password"), &Secret::new("replaced-value")).unwrap();
        assert_eq!(vault.list_names().unwrap(), vec!["connector:db:password", "connector:notion:token"]);
        vault.delete("connector:db:password").unwrap();
        assert_eq!(vault.list_names().unwrap(), vec!["connector:notion:token"]);
        let index = fs::read_to_string(vault.index_path()).unwrap();
        assert!(!index.contains("sekret-value") && !index.contains("replaced-value"));
    }

    #[test]
    fn plain_files_never_hold_the_secret() {
        let home = temp_home("plain");
        let vault = file_vault(&home);
        vault.set("a", &Secret::new("needle-in-haystack")).unwrap();
        let blob = fs::read(secrets_path(&home)).unwrap();
        assert!(!blob.windows(18).any(|window| window == b"needle-in-haystack"));
    }

    #[test]
    fn a_tampered_file_fails_cleanly() {
        let home = temp_home("tamper");
        let vault = file_vault(&home);
        vault.set("a", &Secret::new("value")).unwrap();
        let path = secrets_path(&home);
        let mut blob = fs::read(&path).unwrap();
        let last = blob.len() - 1;
        blob[last] ^= 0x01;
        fs::write(&path, &blob).unwrap();
        let err = vault.get("a").unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        assert!(!err.to_string().contains("value"));
        assert!(vault.set("a", &Secret::new("again")).is_err());
    }

    #[test]
    fn a_truncated_file_fails_cleanly() {
        let home = temp_home("short");
        let vault = file_vault(&home);
        vault.set("a", &Secret::new("value")).unwrap();
        fs::write(secrets_path(&home), [1u8, 2, 3]).unwrap();
        assert_eq!(vault.get("a").unwrap_err().kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn the_wrong_key_fails_cleanly() {
        let home = temp_home("wrongkey");
        let vault = file_vault(&home);
        vault.set("a", &Secret::new("value")).unwrap();
        fs::write(key_path(&home), random_bytes::<KEY_LEN>().unwrap()).unwrap();
        assert_eq!(vault.get("a").unwrap_err().kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn a_malformed_key_fails_cleanly() {
        let home = temp_home("badkey");
        let vault = file_vault(&home);
        vault.set("a", &Secret::new("value")).unwrap();
        fs::write(key_path(&home), [0u8; 5]).unwrap();
        assert_eq!(vault.get("a").unwrap_err().kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn a_missing_key_never_regenerates_over_existing_secrets() {
        let home = temp_home("nokey");
        let vault = file_vault(&home);
        vault.set("a", &Secret::new("value")).unwrap();
        fs::remove_file(key_path(&home)).unwrap();
        assert_eq!(vault.get("a").unwrap_err().kind(), io::ErrorKind::NotFound);
        assert_eq!(vault.set("b", &Secret::new("x")).unwrap_err().kind(), io::ErrorKind::NotFound);
        assert!(!key_path(&home).exists());
    }

    #[test]
    fn the_nonce_changes_on_every_write() {
        let home = temp_home("nonce");
        let vault = file_vault(&home);
        let mut seen = BTreeSet::new();
        for _ in 0..8 {
            vault.set("a", &Secret::new("same")).unwrap();
            let blob = fs::read(secrets_path(&home)).unwrap();
            assert!(seen.insert(blob[..NONCE_LEN].to_vec()));
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_key_file_is_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let home = temp_home("perms");
        file_vault(&home).set("a", &Secret::new("value")).unwrap();
        let mode = |path: PathBuf| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(key_path(&home)), 0o600);
        assert_eq!(mode(secrets_path(&home)), 0o600);
    }

    #[test]
    fn secrets_are_masked_in_debug_and_display() {
        let secret = Secret::new("hunter2");
        assert_eq!(format!("{secret:?}"), "***");
        assert_eq!(format!("{secret}"), "***");
        assert_eq!(format!("{:?}", Some(&secret)), "Some(***)");
        assert_eq!(secret.expose(), "hunter2");
    }

    #[test]
    fn names_are_validated() {
        let home = temp_home("names");
        let vault = file_vault(&home);
        for bad in ["", "line\nbreak", &"x".repeat(MAX_NAME_LEN + 1)] {
            assert_eq!(vault.set(bad, &Secret::new("v")).unwrap_err().kind(), io::ErrorKind::InvalidInput);
            assert_eq!(vault.get(bad).unwrap_err().kind(), io::ErrorKind::InvalidInput);
            assert_eq!(vault.delete(bad).unwrap_err().kind(), io::ErrorKind::InvalidInput);
        }
    }

    fn small_chunks(home: &Home, chunk: usize) -> Vault {
        let mut vault = file_vault(home);
        vault.chunk = chunk;
        vault
    }

    #[test]
    fn a_long_secret_is_split_across_parts_and_joined_back() {
        let home = temp_home("parts");
        let vault = small_chunks(&home, 10);
        let long = "token-é-".repeat(40);
        vault.set("connector:a:access_token", &Secret::new(long.clone())).unwrap();
        assert_eq!(vault.get("connector:a:access_token").unwrap().unwrap().expose(), long);
        assert!(vault.raw_get("connector:a:access_token#1").unwrap().is_some());
        assert_eq!(vault.list_names().unwrap(), vec!["connector:a:access_token"]);
        let again = small_chunks(&home, 10);
        assert_eq!(again.get("connector:a:access_token").unwrap().unwrap().expose(), long);
    }

    #[test]
    fn replacing_a_long_secret_with_a_short_one_drops_the_old_parts() {
        let home = temp_home("shrink");
        let vault = small_chunks(&home, 10);
        vault.set("a", &Secret::new("x".repeat(95))).unwrap();
        assert!(vault.raw_get("a#10").unwrap().is_some());
        vault.set("a", &Secret::new("y".repeat(25))).unwrap();
        assert_eq!(vault.get("a").unwrap().unwrap().expose(), "y".repeat(25));
        assert!(vault.raw_get("a#3").unwrap().is_some());
        assert!(vault.raw_get("a#4").unwrap().is_none());
        vault.set("a", &Secret::new("short")).unwrap();
        assert_eq!(vault.get("a").unwrap().unwrap().expose(), "short");
        assert!(vault.raw_get("a#1").unwrap().is_none());
    }

    #[test]
    fn deleting_a_long_secret_removes_every_part() {
        let home = temp_home("delete-parts");
        let vault = small_chunks(&home, 10);
        vault.set("a", &Secret::new("z".repeat(55))).unwrap();
        vault.delete("a").unwrap();
        assert_eq!(vault.get("a").unwrap(), None);
        for number in 1..=6 {
            assert!(vault.raw_get(&part_name("a", number)).unwrap().is_none());
        }
        assert!(vault.list_names().unwrap().is_empty());
    }

    #[test]
    fn a_secret_that_looks_like_a_parts_marker_still_round_trips() {
        let home = temp_home("marker");
        let vault = file_vault(&home);
        let tricky = format!("{PART_PREFIX}3");
        vault.set("a", &Secret::new(tricky.clone())).unwrap();
        assert_eq!(vault.get("a").unwrap().unwrap().expose(), tricky);
    }

    #[test]
    fn a_missing_part_fails_cleanly() {
        let home = temp_home("lost-part");
        let vault = small_chunks(&home, 10);
        vault.set("a", &Secret::new("q".repeat(35))).unwrap();
        vault.raw_delete("a#2").unwrap();
        assert_eq!(vault.get("a").unwrap_err().kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn a_secret_beyond_the_part_limit_is_refused() {
        let home = temp_home("too-long");
        let vault = small_chunks(&home, 1);
        let err = vault.set("a", &Secret::new("x".repeat(MAX_PARTS + 1))).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        assert_eq!(vault.get("a").unwrap(), None);
    }

    #[test]
    fn the_connector_name_is_namespaced() {
        assert_eq!(connector_name("github", "token"), "connector:github:token");
    }

    #[test]
    fn the_environment_value_picks_the_preference() {
        assert_eq!(Preference::from_env_value(None), Preference::Auto);
        assert_eq!(Preference::from_env_value(Some(OsStr::new(""))), Preference::Auto);
        assert_eq!(Preference::from_env_value(Some(OsStr::new("os"))), Preference::Auto);
        assert_eq!(Preference::from_env_value(Some(OsStr::new("file"))), Preference::File);
        assert_eq!(Preference::from_env_value(Some(OsStr::new(" FILE "))), Preference::File);
    }

    #[test]
    fn an_unavailable_system_store_falls_back_to_the_file() {
        let home = temp_home("fallback");
        let vault = Vault::choose(&home, Err(unavailable("no secret service"))).unwrap();
        assert_eq!(vault.backend(), Backend::File);
    }

    #[test]
    fn other_probe_failures_are_not_hidden() {
        let home = temp_home("probe-error");
        let result = Vault::choose(&home, Err(io::Error::other("boom")));
        assert!(result.is_err());
    }

    #[test]
    fn keyring_errors_map_to_unavailable_only_for_missing_stores() {
        assert_eq!(map_error(keyring::Error::NoDefaultStore).kind(), io::ErrorKind::Unsupported);
        assert_eq!(map_error(keyring::Error::TooLong("x".into(), 1)).kind(), io::ErrorKind::Other);
    }

    #[test]
    fn the_system_store_round_trips_when_one_exists() {
        let home = temp_home("os");
        let service = format!("OctoTest-{}-{}", std::process::id(), now_ms());
        let vault = Vault::open_as(&home, &service, Preference::Auto).unwrap();
        if vault.backend() != Backend::Os {
            eprintln!("no system secret store here, skipping");
            return;
        }
        let name = connector_name("test", "token");
        let outcome = (|| -> io::Result<()> {
            vault.set(&name, &Secret::new("one"))?;
            assert_eq!(vault.get(&name)?.unwrap().expose(), "one");
            vault.set(&name, &Secret::new("two"))?;
            assert_eq!(vault.get(&name)?.unwrap().expose(), "two");
            assert_eq!(vault.list_names()?, vec![name.clone()]);
            let long = "tok-".repeat(1_500);
            vault.set(&name, &Secret::new(long.clone()))?;
            assert_eq!(vault.get(&name)?.unwrap().expose(), long);
            assert_eq!(vault.list_names()?, vec![name.clone()]);
            vault.set(&name, &Secret::new("three"))?;
            assert_eq!(vault.get(&name)?.unwrap().expose(), "three");
            Ok(())
        })();
        vault.delete(&name).unwrap();
        outcome.unwrap();
        assert_eq!(vault.get(&name).unwrap(), None);
        assert!(vault.list_names().unwrap().is_empty());
    }
}
