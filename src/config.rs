use crate::{
    Result,
    secure::{hash, protect, random},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    io::{self, Write},
    os::windows::fs::MetadataExt,
    path::Path,
};
use tempfile::NamedTempFile;
use toml_edit::{DocumentMut, Item, Table, TableLike, Value, value};
use windows_sys::{
    Win32::{
        Foundation::SYSTEMTIME, Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT,
        System::SystemInformation::GetLocalTime, UI::WindowsAndMessaging::*,
    },
    w,
};
use winreg::{RegKey, enums::*};
use zeroize::Zeroize;

const IO: &str = "无法安全写入配置，请检查目录权限和磁盘空间。";
const BACKUP: &str = "无法备份 config.toml，已停止写入。请检查 backups 目录权限和磁盘空间。";
const CONFLICT: &str = "配置已被其他程序修改，请在编辑完成后重试。";
const FORMAT: &str = "配置内容不兼容，请检查 config.toml 和权限配置。";
const CREDENTIAL_PREFIX: &str = "CODEX_HELPER_API_KEY_";
const SIMPLIFIED_CHINESE: &str = "zh-CN";

#[derive(Deserialize)]
pub struct Policy {
    pub apikey: String,
    url: String,
    provider_id: String,
    provider_name: String,
    wire_api: String,
    #[serde(default)]
    supports_websockets: bool,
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

#[derive(Debug, PartialEq)]
pub struct DesktopSettings {
    pub simplified_chinese: bool,
}

fn set_string(table: &mut dyn TableLike, key: &str, text: &str) -> Result<()> {
    let item = table.entry(key).or_insert_with(|| value(text));
    if item.as_str() != Some(text) {
        let current = item.as_value_mut().ok_or(FORMAT)?;
        let mut updated = Value::from(text);
        *updated.decor_mut() = current.decor().clone();
        *current = updated;
    }
    Ok(())
}

fn merge(
    raw: &str,
    state: &mut State,
    c: &Policy,
    env: &str,
    origin: &str,
    installed_by_helper: bool,
) -> Result<(String, DesktopSettings)> {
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
    // Uninstalling the Windows package leaves CODEX_HOME and its language preference intact.
    if installed_by_helper {
        let desktop = doc
            .entry("desktop")
            .or_insert(Item::Table(Table::new()))
            .as_table_like_mut()
            .ok_or(FORMAT)?;
        set_string(desktop, "localeOverride", SIMPLIFIED_CHINESE)?;
    }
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
    table["supports_websockets"] = value(c.supports_websockets);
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
        set_string(doc.as_table_mut(), k, v)?;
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
    if p["env_key"].as_str() != Some(env)
        || p["base_url"].as_str() != Some(&c.url)
        || p["supports_websockets"].as_bool() != Some(c.supports_websockets)
    {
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
    let simplified_chinese = checked
        .get("desktop")
        .and_then(|d| d.get("localeOverride"))
        .and_then(Item::as_str)
        .is_some_and(|locale| locale.eq_ignore_ascii_case(SIMPLIFIED_CHINESE));
    if installed_by_helper && !simplified_chinese {
        return Err(FORMAT);
    }
    Ok((out, DesktopSettings { simplified_chinese }))
}

fn stage(dir: &Path, prefix: &str, data: &[u8]) -> io::Result<NamedTempFile> {
    let mut tmp = tempfile::Builder::new().prefix(prefix).tempfile_in(dir)?;
    tmp.write_all(data)?;
    tmp.as_file().sync_all()?;
    Ok(tmp)
}

pub fn atomic(path: &Path, data: &[u8]) -> Result<()> {
    let tmp = stage(path.parent().ok_or(IO)?, ".tmp", data).map_err(|_| IO)?;
    tmp.persist(path).map_err(|_| IO)?;
    Ok(())
}

fn backup_config(home: &Path, original: &str) -> io::Result<()> {
    let dir = home.join("backups");
    fs::create_dir_all(&dir)?;
    let meta = fs::symlink_metadata(&dir)?;
    if !meta.is_dir() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut t = SYSTEMTIME::default();
    unsafe { GetLocalTime(&mut t) };
    let prefix = format!(
        "config.toml.{:04}{:02}{:02}-{:02}{:02}{:02}.",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    );
    // Only publish the .bak file once the exact pre-merge bytes have been flushed.
    let tmp = stage(&dir, &prefix, original.as_bytes())?;
    let path = tmp.path().with_added_extension("bak");
    tmp.persist_noclobber(path)?;
    Ok(())
}

fn prepare_config(home: &Path, before: Option<&str>, after: &str) -> Result<Option<NamedTempFile>> {
    if before == Some(after) {
        return Ok(None);
    }
    if let Some(original) = before {
        backup_config(home, original).map_err(|_| BACKUP)?;
    }
    stage(home, ".tmp", after.as_bytes())
        .map(Some)
        .map_err(|_| IO)
}

fn commit_config(path: &Path, before: Option<&str>, tmp: NamedTempFile) -> Result<()> {
    if read(path)?.as_deref() != before {
        return Err(CONFLICT);
    }
    if before.is_some() {
        tmp.persist(path).map_err(|_| IO)?;
    } else {
        // A file created by another program needs its own merge and backup.
        tmp.persist_noclobber(path)
            .map_err(|e| match e.error.kind() {
                io::ErrorKind::AlreadyExists => CONFLICT,
                _ => IO,
            })?;
    }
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
fn read(path: &Path) -> Result<Option<String>> {
    if path.is_symlink() {
        return Err("配置文件是符号链接，请手动确认路径。");
    }
    match fs::read_to_string(path) {
        Ok(s) => Ok(Some(s)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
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
    let actual = read(path)?.unwrap_or_default();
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

pub fn apply(
    home: &Path,
    dir: &Path,
    origin: &str,
    c: &Policy,
    installed_by_helper: bool,
) -> Result<DesktopSettings> {
    fs::create_dir_all(home).map_err(|_| IO)?;
    let path = home.join("config.toml");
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
        let raw = before.as_deref().unwrap_or_default();
        let (candidate, settings) = merge(raw, &mut state, c, &env, origin, installed_by_helper)?;
        let update = prepare_config(home, before.as_deref(), &candidate)?;
        if update.is_none() && created.is_none() {
            return Ok(settings);
        }
        let journal = Journal {
            before: raw.to_owned(),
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
            if let Some(tmp) = update {
                commit_config(&path, before.as_deref(), tmp)?;
            }
            if read(&path)?.as_deref() != Some(candidate.as_str()) {
                return Err(CONFLICT);
            }
            Ok(())
        })();
        recover(dir, &path, &reg)?;
        if result != Err(CONFLICT) {
            return result.map(|()| settings);
        }
    }
    Err(CONFLICT)
}

#[cfg(test)]
mod tests {
    use super::*;
    const SITE: &str = "https://config.example.org";
    fn policy_json() -> serde_json::Value {
        serde_json::json!({
            "apikey": "sk-test",
            "url": "https://example.invalid/v1",
            "provider_id": "custom",
            "provider_name": "OpenAI",
            "wire_api": "responses",
            "model": "demo",
            "reasoning_effort": "high",
            "remote_compaction": true,
            "full_access": false,
        })
    }

    fn policy() -> Policy {
        serde_json::from_value(policy_json()).unwrap()
    }

    #[test]
    fn websockets_default_off_and_update_the_managed_provider() {
        let mut state = State::default();
        let mut raw = String::new();
        for setting in [None, Some(true), Some(false)] {
            let mut data = policy_json();
            if let Some(enabled) = setting {
                data["supports_websockets"] = enabled.into();
            }
            let c = serde_json::from_value(data).unwrap();
            (raw, _) = merge(&raw, &mut state, &c, "KEY", SITE, false).unwrap();
            let doc: DocumentMut = raw.parse().unwrap();
            assert_eq!(doc["model_provider"].as_str(), Some("custom"));
            assert_eq!(
                doc["model_providers"]["custom"]["supports_websockets"].as_bool(),
                Some(setting.unwrap_or(false))
            );
        }
    }

    fn backups(home: &Path) -> Vec<Vec<u8>> {
        fs::read_dir(home.join("backups"))
            .unwrap()
            .map(|entry| {
                let file = entry.unwrap();
                let name = file.file_name().into_string().unwrap();
                assert!(name.starts_with("config.toml.") && name.ends_with(".bak"));
                fs::read(file.path()).unwrap()
            })
            .collect()
    }

    #[test]
    fn keeps_exact_backups_before_each_replacement() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("config.toml");
        let original = "# 我的配置\r\nmodel = 'before'  # keep\r\n";
        fs::write(&path, original).unwrap();
        let mut expected = Vec::new();
        for next in ["model = 'second'", "model = 'third'"] {
            let before = read(&path).unwrap();
            let staged = prepare_config(home.path(), before.as_deref(), next)
                .unwrap()
                .unwrap();
            assert_eq!(read(&path).unwrap(), before);
            expected.push(before.as_ref().unwrap().as_bytes().to_vec());
            let copies = backups(home.path());
            assert_eq!(copies.len(), expected.len());
            assert!(expected.iter().all(|v| copies.contains(v)));
            commit_config(&path, before.as_deref(), staged).unwrap();
            assert_eq!(fs::read_to_string(&path).unwrap(), next);
        }
    }

    #[test]
    fn skips_new_and_unchanged_configs_but_backs_up_empty_files() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("config.toml");
        let before = read(&path).unwrap();
        let first = prepare_config(home.path(), before.as_deref(), "model = 'a'")
            .unwrap()
            .unwrap();
        commit_config(&path, before.as_deref(), first).unwrap();
        let before = read(&path).unwrap();
        assert!(
            prepare_config(home.path(), before.as_deref(), "model = 'a'")
                .unwrap()
                .is_none()
        );
        assert!(!home.path().join("backups").exists());

        fs::write(&path, "").unwrap();
        let before = read(&path).unwrap();
        let update = prepare_config(home.path(), before.as_deref(), "model = 'b'")
            .unwrap()
            .unwrap();
        assert_eq!(backups(home.path()), vec![Vec::<u8>::new()]);
        commit_config(&path, before.as_deref(), update).unwrap();
    }

    #[test]
    fn backup_failure_leaves_original_untouched() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("config.toml");
        fs::write(&path, "model = 'before'").unwrap();
        fs::write(home.path().join("backups"), "occupied").unwrap();
        let before = read(&path).unwrap();
        assert_eq!(
            prepare_config(home.path(), before.as_deref(), "model = 'after'").unwrap_err(),
            BACKUP
        );
        assert_eq!(read(&path).unwrap(), before);
        assert_eq!(
            fs::read_to_string(home.path().join("backups")).unwrap(),
            "occupied"
        );
    }

    #[test]
    fn concurrent_creation_or_edit_requires_a_fresh_backup() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("config.toml");
        let create = prepare_config(home.path(), None, "model = 'a'")
            .unwrap()
            .unwrap();
        fs::write(&path, "").unwrap();
        assert_eq!(commit_config(&path, None, create), Err(CONFLICT));
        let update = prepare_config(home.path(), Some(""), "model = 'b'")
            .unwrap()
            .unwrap();
        fs::write(&path, "# concurrent edit").unwrap();
        assert_eq!(commit_config(&path, Some(""), update), Err(CONFLICT));
        let before = read(&path).unwrap();
        assert_eq!(before.as_deref(), Some("# concurrent edit"));
        let retry = prepare_config(home.path(), before.as_deref(), "model = 'c'")
            .unwrap()
            .unwrap();
        assert!(backups(home.path()).contains(&b"# concurrent edit".to_vec()));
        commit_config(&path, before.as_deref(), retry).unwrap();
    }

    #[test]
    fn first_install_defaults_to_simplified_chinese_and_preserves_other_settings() {
        for raw in [
            "",
            "[desktop]\nconversationDetailMode = 'full'\n",
            "desktop.conversationDetailMode = 'full'\n",
            "desktop = { conversationDetailMode = 'full' }\n",
        ] {
            let mut state = State::default();
            let c = policy();
            let (first, settings) = merge(raw, &mut state, &c, "KEY", SITE, true).unwrap();
            assert!(settings.simplified_chinese);
            let doc: DocumentMut = first.parse().unwrap();
            assert_eq!(doc["desktop"]["localeOverride"].as_str(), Some("zh-CN"));
            if !raw.is_empty() {
                assert_eq!(
                    doc["desktop"]["conversationDetailMode"].as_str(),
                    Some("full")
                );
            }
            assert_eq!(
                merge(&first, &mut state, &c, "KEY", SITE, true).unwrap(),
                (first, settings)
            );
        }
    }

    #[test]
    fn reinstall_replaces_the_previous_language_and_preserves_other_settings() {
        for raw in [
            "[desktop]\nlocaleOverride = 'en-US' # language\nconversationDetailMode = 'full'\n",
            "desktop = { localeOverride = 'zh-TW', conversationDetailMode = 'full' }\n",
            "desktop.localeOverride = ''\ndesktop.conversationDetailMode = 'full'\n",
        ] {
            let mut state = State::default();
            let c = policy();
            let (updated, settings) = merge(raw, &mut state, &c, "KEY", SITE, true).unwrap();
            assert!(settings.simplified_chinese);
            let doc: DocumentMut = updated.parse().unwrap();
            assert_eq!(doc["desktop"]["localeOverride"].as_str(), Some("zh-CN"));
            assert_eq!(
                doc["desktop"]["conversationDetailMode"].as_str(),
                Some("full")
            );
            if raw.contains("# language") {
                assert!(updated.contains("# language"));
            }
            assert_eq!(
                merge(&updated, &mut state, &c, "KEY", SITE, true).unwrap(),
                (updated, settings)
            );
        }
    }

    #[test]
    fn existing_installs_keep_explicit_language_or_auto_detect() {
        let c = policy();
        for raw in [
            "[desktop]\nlocaleOverride = 'en-US' # user setting\n",
            "desktop = { localeOverride = 'zh-TW' }\n",
            "desktop.localeOverride = ''\n",
        ] {
            let (result, settings) =
                merge(raw, &mut State::default(), &c, "KEY", SITE, false).unwrap();
            assert!(!settings.simplified_chinese);
            assert!(result.contains(raw));
            assert!(!result.contains("zh-CN"));
        }
        for raw in ["", "[desktop]\nconversationDetailMode = 'full'\n"] {
            let (result, settings) =
                merge(raw, &mut State::default(), &c, "KEY", SITE, false).unwrap();
            assert!(!settings.simplified_chinese);
            assert!(!result.contains("localeOverride"));
        }
        let (_, existing) = merge(
            "desktop.localeOverride = 'zh-CN'\n",
            &mut State::default(),
            &c,
            "KEY",
            SITE,
            false,
        )
        .unwrap();
        assert!(existing.simplified_chinese);
    }

    #[test]
    fn preserves_edits_and_is_idempotent() {
        let raw = "# hello\nmodel = 'before' # comment\n[model_providers.custom]\nname='local'\n";
        let mut state = State::default();
        let mut c = policy();
        let (first, settings) = merge(raw, &mut state, &c, "TEST_KEY", SITE, false).unwrap();
        assert!(
            first.contains("custom_2")
                && first.contains("name='local'")
                && first.contains("# comment")
                && !first.contains("sk-test")
        );
        assert_eq!(
            merge(&first, &mut state, &c, "TEST_KEY", SITE, false).unwrap(),
            (first.clone(), settings)
        );
        c.remote_compaction = false;
        let (changed, _) = merge(&first, &mut state, &c, "TEST_KEY", SITE, false).unwrap();
        assert!(changed.contains("unsupported") && !changed.contains("custom_3"));
        let edited = changed.replace("OpenAI", "edited");
        assert!(
            merge(&edited, &mut state, &c, "NEW_KEY", SITE, false)
                .unwrap()
                .0
                .contains("custom_3")
        );
        assert!(merge("[bad", &mut state, &c, "TEST_KEY", SITE, false).is_err());
    }
    #[test]
    fn same_provider_on_different_config_origins_keeps_separate_credentials() {
        let mut state = State::default();
        let c = policy();
        let (first, _) = merge("", &mut state, &c, "FIRST", SITE, false).unwrap();
        let (second, _) = merge(
            &first,
            &mut state,
            &c,
            "SECOND",
            "https://other.example.org",
            false,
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
        assert_eq!(read(&path).unwrap().as_deref(), Some("# concurrent"));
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
        let (first, _) = merge(
            "sandbox_mode='read-only'\n",
            &mut state,
            &c,
            "KEY",
            SITE,
            false,
        )
        .unwrap();
        assert!(first.contains("danger-full-access") && !first.contains("default_permissions"));
        c.full_access = false;
        let (second, _) = merge(&first, &mut state, &c, "KEY", SITE, false).unwrap();
        assert!(second.contains("read-only") && !second.contains("approval_policy"));
    }
}
