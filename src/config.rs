use crate::{
    Result,
    secure::{hash, protect, random},
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, io::Write, path::Path};
use toml_edit::{DocumentMut, Item, Table, value};
use windows_sys::{Win32::UI::WindowsAndMessaging::*, w};
use winreg::{RegKey, enums::*};
use zeroize::Zeroize;

const IO: &str = "无法安全写入配置，请检查目录权限和磁盘空间。";
const CONFLICT: &str = "配置已被其他程序修改，请在编辑完成后重试。";
const FORMAT: &str = "配置内容不兼容，请检查 config.toml 和权限配置。";
const CREDENTIAL_PREFIX: &str = "CODEX_HELPER_API_KEY_";

#[derive(Deserialize)]
pub struct Policy {
    pub apikey: String,
    url: String,
    provider_id: String,
    provider_name: String,
    wire_api: String,
    model: String,
    reasoning_effort: String,
    remote_compaction: bool,
    full_access: bool,
}
impl Drop for Policy {
    fn drop(&mut self) {
        self.apikey.zeroize()
    }
}
impl Policy {
    fn logical_id(&self, origin: &str) -> String {
        format!("{origin}/{}", self.provider_id)
    }
}

#[derive(Serialize, Deserialize, Default)]
struct State {
    providers: BTreeMap<String, Owned>,
    permissions: Option<Permissions>,
}
#[derive(Serialize, Deserialize)]
struct Owned {
    id: String,
    table: String,
    env: String,
    key_hash: String,
}
#[derive(Serialize, Deserialize)]
struct Permissions {
    mode: String,
    original: Option<String>,
    approval: Option<String>,
}

fn permissions(doc: &mut DocumentMut, state: &mut State, enable: bool) -> Result<()> {
    if let Some(saved) = &state.permissions {
        let expected = if saved.mode == "sandbox_mode" {
            "danger-full-access"
        } else {
            ":danger-full-access"
        };
        let intact = doc.get(&saved.mode).and_then(Item::as_str) == Some(expected)
            && doc.get("approval_policy").and_then(Item::as_str) == Some("never");
        if !intact && enable {
            return Err("权限已由用户修改，请先核对现有权限。");
        }
        if intact && enable {
            return Ok(());
        }
        for (field, original, set) in [
            (&saved.mode[..], &saved.original, expected),
            ("approval_policy", &saved.approval, "never"),
        ] {
            if doc.get(field).and_then(Item::as_str) == Some(set) {
                if let Some(v) = original {
                    doc[field] = value(v)
                } else {
                    doc.remove(field);
                }
            }
        }
        state.permissions = None;
    } else if enable {
        let legacy =
            doc.contains_key("sandbox_mode") || doc.contains_key("sandbox_workspace_write");
        if legacy && doc.contains_key("default_permissions") {
            return Err(FORMAT);
        }
        let (mode, setting) = if legacy {
            ("sandbox_mode", "danger-full-access")
        } else {
            ("default_permissions", ":danger-full-access")
        };
        let original = |k: &str| {
            doc.get(k)
                .map(|v| v.as_str().map(String::from).ok_or(FORMAT))
                .transpose()
        };
        state.permissions = Some(Permissions {
            mode: mode.into(),
            original: original(mode)?,
            approval: original("approval_policy")?,
        });
        doc[mode] = value(setting);
        doc["approval_policy"] = value("never");
    }
    Ok(())
}

fn merge(raw: &str, state: &mut State, c: &Policy, env: &str, origin: &str) -> Result<String> {
    if c.wire_api != "responses"
        || !c.url.starts_with("https://")
        || !c.apikey.starts_with("sk-")
        || c.apikey.len() < 4
        || c.apikey.contains(['\r', '\n', '\0'])
        || c.provider_id.is_empty()
        || !c
            .provider_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        || c.remote_compaction && c.provider_name != "OpenAI"
    {
        return Err(FORMAT);
    }
    let mut doc: DocumentMut = raw.parse().map_err(|_| FORMAT)?;
    permissions(&mut doc, state, c.full_access)?;
    let logical = c.logical_id(origin);
    let providers = doc
        .entry("model_providers")
        .or_insert(Item::Table(Table::new()))
        .as_table_mut()
        .ok_or(FORMAT)?;
    let old = state.providers.get(&logical).filter(|old| {
        providers
            .get(&old.id)
            .is_some_and(|v| hash(v.to_string().as_bytes()) == old.table)
    });
    let id = if let Some(old) = old {
        old.id.clone()
    } else {
        let mut id = c.provider_id.clone();
        let mut n = 2;
        while providers.contains_key(&id) {
            id = format!("{}_{n}", c.provider_id);
            n += 1
        }
        id
    };
    let mut table = Table::new();
    table["name"] = value(&c.provider_name);
    table["base_url"] = value(&c.url);
    table["wire_api"] = value("responses");
    table["env_key"] = value(env);
    let mut caps = Table::new();
    caps["remote_compaction"] = value(if c.remote_compaction {
        "v2"
    } else {
        "unsupported"
    });
    table["capabilities"] = Item::Table(caps);
    providers[&id] = Item::Table(table);
    for (k, v) in [
        ("model_provider", &id),
        ("model", &c.model),
        ("model_reasoning_effort", &c.reasoning_effort),
    ] {
        if doc.get(k).and_then(Item::as_str) != Some(v) {
            let mut updated = value(v);
            if let Some(original) = doc.get(k).and_then(Item::as_value) {
                *updated.as_value_mut().unwrap().decor_mut() = original.decor().clone();
            }
            doc[k] = updated;
        }
    }
    let out = doc.to_string();
    let checked: DocumentMut = out.parse().map_err(|_| FORMAT)?;
    if checked.get("model_provider").and_then(Item::as_str) != Some(&id)
        || checked.get("model").and_then(Item::as_str) != Some(&c.model)
        || checked.get("model_reasoning_effort").and_then(Item::as_str) != Some(&c.reasoning_effort)
    {
        return Err(FORMAT);
    }
    let p = &checked["model_providers"][&id];
    if p["env_key"].as_str() != Some(env) || p["base_url"].as_str() != Some(&c.url) {
        return Err(FORMAT);
    }
    state.providers.insert(
        logical,
        Owned {
            id,
            table: hash(p.to_string().as_bytes()),
            env: env.into(),
            key_hash: hash(c.apikey.as_bytes()),
        },
    );
    Ok(out)
}

pub fn atomic(path: &Path, data: &[u8]) -> Result<()> {
    let mut tmp = tempfile::NamedTempFile::new_in(path.parent().ok_or(IO)?).map_err(|_| IO)?;
    tmp.write_all(data).map_err(|_| IO)?;
    tmp.as_file().sync_all().map_err(|_| IO)?;
    tmp.persist(path).map_err(|_| IO)?;
    Ok(())
}
fn save<T: Serialize>(file: &Path, data: &T) -> Result<()> {
    let mut plain = serde_json::to_vec(data).map_err(|_| IO)?;
    let encrypted = protect(&plain, true);
    plain.zeroize();
    atomic(file, &encrypted?)
}
fn load<T: serde::de::DeserializeOwned>(file: &Path) -> Result<T> {
    serde_json::from_slice(&protect(&fs::read(file).map_err(|_| IO)?, false)?).map_err(|_| IO)
}
fn read(path: &Path) -> Result<String> {
    match fs::read_to_string(path) {
        Ok(s) => Ok(s),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(_) => Err(IO),
    }
}
fn broadcast() {
    unsafe {
        SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            0,
            w!("Environment") as isize,
            SMTO_ABORTIFHUNG,
            1000,
            std::ptr::null_mut(),
        );
    }
}
#[derive(Serialize, Deserialize)]
struct Journal {
    before: String,
    after: String,
    previous_state: Option<Vec<u8>>,
    created: Option<String>,
    key_hash: String,
    old: Option<OldCredential>,
    state: State,
}
#[derive(Serialize, Deserialize)]
struct OldCredential {
    name: String,
    value: String,
}
impl Drop for OldCredential {
    fn drop(&mut self) {
        self.value.zeroize();
    }
}
fn remove_owned(reg: &RegKey, name: &str, expected: &str, current: &str) -> Result<()> {
    if name.starts_with(CREDENTIAL_PREFIX)
        && !current.contains(name)
        && reg
            .get_value::<String, _>(name)
            .is_ok_and(|s| hash(s.as_bytes()) == expected)
    {
        reg.delete_value(name).map_err(|_| IO)?;
        broadcast();
    }
    Ok(())
}
fn recover(dir: &Path, path: &Path, reg: &RegKey) -> Result<()> {
    let marker = dir.join("pending");
    if !marker.try_exists().map_err(|_| IO)? {
        return Ok(());
    }
    let j: Journal = load(&marker)?;
    let actual = read(path)?;
    if hash(actual.as_bytes()) == j.after {
        save(&dir.join("state"), &j.state)?;
        atomic(&dir.join("backup"), &fs::read(&marker).map_err(|_| IO)?)?;
        if let Some(credential) = j.old {
            remove_owned(
                reg,
                &credential.name,
                &hash(credential.value.as_bytes()),
                &actual,
            )?
        }
    } else if let Some(name) = j.created {
        remove_owned(reg, &name, &j.key_hash, &actual)?
    }
    fs::remove_file(marker).map_err(|_| IO)
}

pub fn apply(home: &Path, dir: &Path, origin: &str, c: &Policy) -> Result<()> {
    fs::create_dir_all(home).map_err(|_| IO)?;
    let path = home.join("config.toml");
    if path.is_symlink() {
        return Err("配置文件是符号链接，请手动确认路径。");
    }
    let (reg, _) = RegKey::predef(HKEY_CURRENT_USER)
        .create_subkey("Environment")
        .map_err(|_| IO)?;
    recover(dir, &path, &reg)?;
    for _ in 0..3 {
        let mut state: State = if dir.join("state").try_exists().map_err(|_| IO)? {
            load(&dir.join("state"))?
        } else {
            State::default()
        };
        let before = read(&path)?;
        let old = state.providers.get(&c.logical_id(origin));
        let existing = old.filter(|o| {
            reg.get_value::<String, _>(&o.env)
                .is_ok_and(|key| key == c.apikey && hash(key.as_bytes()) == o.key_hash)
        });
        let env = if let Some(o) = existing {
            o.env.clone()
        } else {
            format!(
                "{CREDENTIAL_PREFIX}{}",
                hash(random()?.as_bytes())[..24].to_ascii_uppercase()
            )
        };
        let created = existing.is_none().then(|| env.clone());
        let old_value = old.filter(|o| o.env != env).and_then(|o| {
            let value = reg.get_value::<String, _>(&o.env).ok()?;
            (hash(value.as_bytes()) == o.key_hash).then(|| OldCredential {
                name: o.env.clone(),
                value,
            })
        });
        let candidate = merge(&before, &mut state, c, &env, origin)?;
        if before == candidate && created.is_none() {
            return Ok(());
        }
        let journal = Journal {
            before: before.clone(),
            after: hash(candidate.as_bytes()),
            previous_state: if dir.join("state").try_exists().map_err(|_| IO)? {
                Some(fs::read(dir.join("state")).map_err(|_| IO)?)
            } else {
                None
            },
            created: created.clone(),
            key_hash: hash(c.apikey.as_bytes()),
            old: old_value.filter(|v| !candidate.contains(&v.name)),
            state,
        };
        save(&dir.join("pending"), &journal)?;
        let result = (|| {
            if created.is_some() {
                reg.set_value(&env, &c.apikey).map_err(|_| IO)?;
                if reg.get_value::<String, _>(&env).map_err(|_| IO)? != c.apikey {
                    return Err(IO);
                }
                broadcast();
            }
            if read(&path)? != before {
                return Err(CONFLICT);
            }
            atomic(&path, candidate.as_bytes())?;
            if read(&path)? != candidate {
                return Err(CONFLICT);
            }
            Ok(())
        })();
        recover(dir, &path, &reg)?;
        if result != Err(CONFLICT) {
            return result;
        }
    }
    Err(CONFLICT)
}

#[cfg(test)]
mod tests {
    use super::*;
    const SITE: &str = "https://config.example.org";
    fn policy() -> Policy {
        Policy {
            apikey: "sk-test".into(),
            url: "https://example.invalid/v1".into(),
            provider_id: "custom".into(),
            provider_name: "OpenAI".into(),
            wire_api: "responses".into(),
            model: "demo".into(),
            reasoning_effort: "high".into(),
            remote_compaction: true,
            full_access: false,
        }
    }
    #[test]
    fn preserves_edits_and_is_idempotent() {
        let raw = "# hello\nmodel = 'before' # comment\n[model_providers.custom]\nname='local'\n";
        let mut state = State::default();
        let mut c = policy();
        let first = merge(raw, &mut state, &c, "TEST_KEY", SITE).unwrap();
        assert!(
            first.contains("custom_2")
                && first.contains("name='local'")
                && first.contains("# comment")
                && !first.contains("sk-test")
        );
        assert_eq!(
            merge(&first, &mut state, &c, "TEST_KEY", SITE).unwrap(),
            first
        );
        c.remote_compaction = false;
        let changed = merge(&first, &mut state, &c, "TEST_KEY", SITE).unwrap();
        assert!(changed.contains("unsupported") && !changed.contains("custom_3"));
        let edited = changed.replace("OpenAI", "edited");
        assert!(
            merge(&edited, &mut state, &c, "NEW_KEY", SITE)
                .unwrap()
                .contains("custom_3")
        );
        assert!(merge("[bad", &mut state, &c, "TEST_KEY", SITE).is_err());
    }
    #[test]
    fn same_provider_on_different_config_origins_keeps_separate_credentials() {
        let mut state = State::default();
        let c = policy();
        let first = merge("", &mut state, &c, "FIRST", SITE).unwrap();
        let second = merge(
            &first,
            &mut state,
            &c,
            "SECOND",
            "https://other.example.org",
        )
        .unwrap();
        let doc: DocumentMut = second.parse().unwrap();
        assert_eq!(
            doc["model_providers"]["custom"]["env_key"].as_str(),
            Some("FIRST")
        );
        assert_eq!(
            doc["model_providers"]["custom_2"]["env_key"].as_str(),
            Some("SECOND")
        );
        assert_eq!(state.providers.len(), 2);
    }
    #[test]
    fn interrupted_commit_keeps_concurrent_edits_and_protects_backup() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let path = dir.join("config.toml");
        let reg = RegKey::predef(HKEY_CURRENT_USER);
        let entry = Journal {
            before: "# previous".into(),
            after: hash(b"# updated"),
            previous_state: None,
            created: None,
            key_hash: String::new(),
            old: None,
            state: State::default(),
        };
        save(&dir.join("pending"), &entry).unwrap();
        atomic(&path, b"# concurrent").unwrap();
        recover(dir, &path, &reg).unwrap();
        assert_eq!(read(&path).unwrap(), "# concurrent");
        assert!(!dir.join("state").exists());
        save(&dir.join("pending"), &entry).unwrap();
        atomic(&path, b"# updated").unwrap();
        recover(dir, &path, &reg).unwrap();
        let backup: Journal = load(&dir.join("backup")).unwrap();
        assert_eq!(backup.before, "# previous");
        assert!(dir.join("state").exists());
        assert!(!dir.join("pending").exists());
    }
    #[test]
    fn consent_is_reversible() {
        let mut c = policy();
        c.full_access = true;
        let mut state = State::default();
        let first = merge("sandbox_mode='read-only'\n", &mut state, &c, "KEY", SITE).unwrap();
        assert!(first.contains("danger-full-access") && !first.contains("default_permissions"));
        c.full_access = false;
        let second = merge(&first, &mut state, &c, "KEY", SITE).unwrap();
        assert!(second.contains("read-only") && !second.contains("approval_policy"));
    }
}
