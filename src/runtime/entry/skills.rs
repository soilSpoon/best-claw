use std::{fs, path::PathBuf};

use crate::{
    core::secure_actions::{SecureGatewayAction, SecureGatewayActionKind},
    runtime::{
        config_files::{profile_dir_path, write_file},
        secure_actions_store::FileSecureActionsStore,
        skills::load_profile_skills,
        skills_registry::search_registry_skills,
    },
};

fn skills_dir_path() -> Result<PathBuf, String> {
    Ok(profile_dir_path()?.join("skills"))
}

fn validate_skill_name(name: &str) -> Result<String, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("skill name is required".to_string());
    }
    if trimmed.contains('/') || trimmed.contains('\\') {
        return Err("skill name must not contain path separators".to_string());
    }
    Ok(trimmed.to_string())
}

fn skill_file_path(name: &str) -> Result<PathBuf, String> {
    let validated = validate_skill_name(name)?;
    Ok(skills_dir_path()?.join(format!("{validated}.md")))
}

fn build_skill_template(name: &str) -> String {
    format!(
        "# {name}\n\n## Purpose\nDescribe what this skill does.\n\n## Usage\n- Trigger conditions\n- Input expectations\n- Output expectations\n\n## Rules\n- Keep responses concise\n- Ask clarifying questions when needed\n"
    )
}

fn secure_actions_store() -> Result<FileSecureActionsStore, String> {
    Ok(FileSecureActionsStore::new(
        profile_dir_path()?.join("skills-secure-actions.toml"),
    ))
}

fn render_pending_action(action: &SecureGatewayAction) -> String {
    let requested = match &action.kind {
        SecureGatewayActionKind::SkillAddTemplate { name } => {
            format!("skills add {name} --template")
        }
    };
    format!(
        "code={} sender_id={} chat_id={} requested_at={} command={}",
        action.code,
        action.requested_by_sender_id,
        action.requested_in_chat_id,
        action.created_at_epoch_secs,
        requested,
    )
}

pub fn run_skills_pending() -> (i32, String) {
    let store = match secure_actions_store() {
        Ok(value) => value,
        Err(err) => return (2, err),
    };
    let pending = match store.list_pending() {
        Ok(value) => value,
        Err(err) => return (2, err),
    };

    if pending.is_empty() {
        return (0, "no pending security approvals".to_string());
    }

    let lines = pending
        .iter()
        .map(render_pending_action)
        .collect::<Vec<String>>()
        .join("\n");
    (0, lines)
}

pub fn run_skills_approve(code: &str) -> (i32, String) {
    let trimmed = code.trim();
    if trimmed.is_empty() {
        return (2, "approval code is required".to_string());
    }

    let store = match secure_actions_store() {
        Ok(value) => value,
        Err(err) => return (2, err),
    };

    let action = match store.take_pending_by_code(trimmed) {
        Ok(Some(value)) => value,
        Ok(None) => return (1, format!("pending approval not found: {trimmed}")),
        Err(err) => return (2, err),
    };

    match action.kind {
        SecureGatewayActionKind::SkillAddTemplate { name } => {
            let (exit_code, output) = run_skills_add(&name, None, true);
            if exit_code == 0 {
                (
                    0,
                    format!(
                        "{}\napproved request {} from sender {}",
                        output, trimmed, action.requested_by_sender_id
                    ),
                )
            } else {
                (exit_code, output)
            }
        }
    }
}

pub fn run_skills_list(json: bool) -> (i32, String) {
    let profile_dir = match profile_dir_path() {
        Ok(path) => path,
        Err(err) => return (2, err),
    };

    let skills = match load_profile_skills(&profile_dir) {
        Ok(value) => value,
        Err(err) => return (2, err),
    };

    if json {
        let payload = skills
            .iter()
            .map(|skill| {
                serde_json::json!({
                    "name": skill.name,
                    "version": skill.version,
                    "source": skill.source,
                })
            })
            .collect::<Vec<serde_json::Value>>();
        return (0, serde_json::json!(payload).to_string());
    }

    if skills.is_empty() {
        return (0, "no skills installed".to_string());
    }

    let lines = skills
        .iter()
        .map(|skill| format!("{} (v{}) - {}", skill.name, skill.version, skill.source))
        .collect::<Vec<String>>()
        .join("\n");
    (0, lines)
}

pub fn run_skills_find(query: &str, limit: Option<u32>, json: bool) -> (i32, String) {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return (2, "skills find requires a query".to_string());
    }

    let skills = match search_registry_skills(trimmed, limit) {
        Ok(value) => value,
        Err(err) => return (2, format!("failed searching skills registry: {err}")),
    };

    if json {
        let payload = skills
            .iter()
            .map(|skill| {
                serde_json::json!({
                    "name": skill.name,
                    "version": skill.version,
                    "author": skill.author,
                    "summary": skill.summary,
                    "source": skill.source_url,
                    "install_hint": format!("download source then run: best-claw skills add {} <path>", skill.name),
                })
            })
            .collect::<Vec<serde_json::Value>>();
        return (0, serde_json::json!(payload).to_string());
    }

    if skills.is_empty() {
        return (0, "no matching skills found in registry".to_string());
    }

    let lines = skills
        .iter()
        .map(|skill| {
            let version = skill.version.as_deref().unwrap_or("?");
            let author = skill.author.as_deref().unwrap_or("unknown");
            let summary = skill.summary.as_deref().unwrap_or("(no summary)");
            let source = skill.source_url.as_deref().unwrap_or("(no source)");
            format!(
                "{} (v{}) by {}\n  {}\n  source: {}\n  install: best-claw skills add {} <path>",
                skill.name, version, author, summary, source, skill.name
            )
        })
        .collect::<Vec<String>>()
        .join("\n\n");
    (0, lines)
}

pub fn run_skills_add(name: &str, source_path: Option<&str>, template: bool) -> (i32, String) {
    let dest = match skill_file_path(name) {
        Ok(path) => path,
        Err(err) => return (2, err),
    };

    if dest.exists() {
        return (1, format!("skill already exists: {}", name.trim()));
    }

    if template && source_path.is_some() {
        return (
            2,
            "skills add accepts either a source path or --template, not both".to_string(),
        );
    }

    let content = if template {
        build_skill_template(name.trim())
    } else if let Some(path) = source_path {
        match fs::read_to_string(path) {
            Ok(value) => value,
            Err(err) => return (2, format!("failed reading source {}: {err}", path.trim())),
        }
    } else {
        return (2, "skills add requires <path> or --template".to_string());
    };

    if let Err(err) = write_file(&dest, &content) {
        return (2, err);
    }

    if template {
        (0, format!("installed skill {} from template", name.trim()))
    } else {
        (0, format!("installed skill {}", name.trim()))
    }
}

pub fn run_skills_remove(name: &str) -> (i32, String) {
    let path = match skill_file_path(name) {
        Ok(path) => path,
        Err(err) => return (2, err),
    };

    if !path.exists() {
        return (1, format!("skill not found: {}", name.trim()));
    }

    if let Err(err) = fs::remove_file(&path) {
        return (2, format!("failed removing {}: {err}", path.display()));
    }

    (0, format!("removed skill {}", name.trim()))
}

pub fn run_skills_show(name: &str) -> (i32, String) {
    let path = match skill_file_path(name) {
        Ok(path) => path,
        Err(err) => return (2, err),
    };

    match fs::read_to_string(&path) {
        Ok(content) => (0, content),
        Err(_) => (1, format!("skill not found: {}", name.trim())),
    }
}

pub fn run_skills_update(name: &str, source_path: &str) -> (i32, String) {
    let dest = match skill_file_path(name) {
        Ok(path) => path,
        Err(err) => return (2, err),
    };

    if !dest.exists() {
        return (1, format!("skill not found: {}", name.trim()));
    }

    let content = match fs::read_to_string(source_path) {
        Ok(value) => value,
        Err(err) => {
            return (
                2,
                format!("failed reading source {}: {err}", source_path.trim()),
            );
        }
    };

    if let Err(err) = write_file(&dest, &content) {
        return (2, err);
    }

    (0, format!("updated skill {}", name.trim()))
}

#[cfg(test)]
mod tests {
    use std::{
        ffi::OsString,
        fs,
        path::PathBuf,
        time::{SystemTime, UNIX_EPOCH},
    };

    use super::{
        run_skills_add, run_skills_approve, run_skills_list, run_skills_pending, run_skills_remove,
        run_skills_show, run_skills_update,
    };

    fn unique_temp_path(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time")
            .as_nanos();
        std::env::temp_dir().join(format!("best-claw-{name}-{}-{nanos}", std::process::id()))
    }

    fn with_temp_home<T>(name: &str, f: impl FnOnce(PathBuf) -> T) -> T {
        let lock = crate::test_support::env_lock();
        let home = unique_temp_path(name);
        fs::create_dir_all(&home).expect("create temp home");
        let previous: Option<OsString> = std::env::var_os("HOME");
        unsafe {
            std::env::set_var("HOME", &home);
        }
        let result = f(home.clone());
        match previous {
            Some(value) => unsafe {
                std::env::set_var("HOME", value);
            },
            None => unsafe {
                std::env::remove_var("HOME");
            },
        }
        let _ = fs::remove_dir_all(home);
        drop(lock);
        result
    }

    #[test]
    fn list_returns_empty_when_no_skills() {
        with_temp_home("skills-list-empty", |_| {
            let (code, output) = run_skills_list(false);
            assert_eq!(code, 0);
            assert_eq!(output, "no skills installed");
        });
    }

    #[test]
    fn list_json_returns_array_when_no_skills() {
        with_temp_home("skills-list-json-empty", |_| {
            let (code, output) = run_skills_list(true);
            assert_eq!(code, 0);
            assert_eq!(output, "[]");
        });
    }

    #[test]
    fn add_show_update_remove_skill_lifecycle() {
        with_temp_home("skills-lifecycle", |home| {
            let source = home.join("source.md");
            fs::write(&source, "# skill one\n").expect("write source");

            let (add_code, add_output) =
                run_skills_add("calendar", Some(source.to_string_lossy().as_ref()), false);
            assert_eq!(add_code, 0);
            assert_eq!(add_output, "installed skill calendar");

            let (show_code, show_output) = run_skills_show("calendar");
            assert_eq!(show_code, 0);
            assert_eq!(show_output, "# skill one\n");

            fs::write(&source, "# skill two\n").expect("rewrite source");
            let (update_code, update_output) =
                run_skills_update("calendar", source.to_string_lossy().as_ref());
            assert_eq!(update_code, 0);
            assert_eq!(update_output, "updated skill calendar");

            let (show_after_code, show_after_output) = run_skills_show("calendar");
            assert_eq!(show_after_code, 0);
            assert_eq!(show_after_output, "# skill two\n");

            let (remove_code, remove_output) = run_skills_remove("calendar");
            assert_eq!(remove_code, 0);
            assert_eq!(remove_output, "removed skill calendar");

            let (show_missing_code, show_missing_output) = run_skills_show("calendar");
            assert_eq!(show_missing_code, 1);
            assert_eq!(show_missing_output, "skill not found: calendar");
        });
    }

    #[test]
    fn add_template_creates_skill_file() {
        with_temp_home("skills-template", |_| {
            let (add_code, add_output) = run_skills_add("planner", None, true);
            assert_eq!(add_code, 0);
            assert_eq!(add_output, "installed skill planner from template");

            let (show_code, show_output) = run_skills_show("planner");
            assert_eq!(show_code, 0);
            assert!(show_output.contains("# planner"));
            assert!(show_output.contains("## Purpose"));
        });
    }

    #[test]
    fn pending_and_approve_runs_security_gated_install() {
        with_temp_home("skills-pending-approve", |home| {
            let store_path = home.join(".best-claw/profile/skills-secure-actions.toml");
            let parent = store_path.parent().expect("store parent");
            fs::create_dir_all(parent).expect("create store parent");
            fs::write(
                &store_path,
                "[[pending]]\ncode = \"abcd1234\"\nrequested_by_sender_id = 77\nrequested_in_chat_id = \"chat-77\"\ncreated_at_epoch_secs = 1\nkind = { SkillAddTemplate = { name = \"planner\" } }\n",
            )
            .expect("write pending action");

            let (pending_code, pending_output) = run_skills_pending();
            assert_eq!(pending_code, 0);
            assert!(pending_output.contains("code=abcd1234"));
            assert!(pending_output.contains("skills add planner --template"));

            let (approve_code, approve_output) = run_skills_approve("abcd1234");
            assert_eq!(approve_code, 0);
            assert!(approve_output.contains("installed skill planner from template"));
            assert!(approve_output.contains("approved request abcd1234 from sender 77"));

            let (show_code, show_output) = run_skills_show("planner");
            assert_eq!(show_code, 0);
            assert!(show_output.contains("# planner"));

            let (pending_after_code, pending_after_output) = run_skills_pending();
            assert_eq!(pending_after_code, 0);
            assert_eq!(pending_after_output, "no pending security approvals");
        });
    }
}
