use std::{collections::HashMap, fs, path::Path};

use crate::runtime::builtin_skills::load_builtin_skills;

#[derive(Debug, Clone)]
pub(crate) struct SkillDescriptor {
    pub name: String,
    pub version: String,
    pub source: String,
    pub inline_body: Option<String>,
}

pub(crate) fn load_profile_skills(profile_dir: &Path) -> Result<Vec<SkillDescriptor>, String> {
    let skills_dir = profile_dir.join("skills");
    if !skills_dir.exists() {
        return Ok(Vec::new());
    }

    let entries = fs::read_dir(&skills_dir)
        .map_err(|err| format!("failed reading skills dir {}: {err}", skills_dir.display()))?;

    let mut skills = Vec::new();
    for entry in entries {
        let entry = match entry {
            Ok(value) => value,
            Err(_) => continue,
        };
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_stem().and_then(|v| v.to_str()) else {
            continue;
        };
        if name.trim().is_empty() {
            continue;
        }
        skills.push(SkillDescriptor {
            name: name.to_string(),
            version: "1".to_string(),
            source: path.to_string_lossy().to_string(),
            inline_body: None,
        });
    }

    Ok(skills)
}

pub(crate) fn load_all_skills(profile_dir: &Path) -> Result<Vec<SkillDescriptor>, String> {
    let mut by_name = HashMap::<String, SkillDescriptor>::new();

    for skill in load_builtin_skills() {
        by_name.insert(skill.name.clone(), skill);
    }

    for skill in load_profile_skills(profile_dir)? {
        by_name.insert(skill.name.clone(), skill);
    }

    let mut merged = by_name.into_values().collect::<Vec<SkillDescriptor>>();
    merged.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(merged)
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        time::{SystemTime, UNIX_EPOCH},
    };

    use super::{load_all_skills, load_profile_skills};

    fn temp_dir(prefix: &str) -> std::path::PathBuf {
        let epoch = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("epoch")
            .as_nanos();
        std::env::temp_dir().join(format!("best_claw_{prefix}_{epoch}"))
    }

    #[test]
    fn load_profile_skills_returns_empty_without_skills_dir() {
        let dir = temp_dir("skills_missing");
        fs::create_dir_all(&dir).expect("create temp root");
        let loaded = load_profile_skills(&dir).expect("load skills");
        assert!(loaded.is_empty());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn load_profile_skills_reads_skill_files() {
        let dir = temp_dir("skills_present");
        let skills_dir = dir.join("skills");
        fs::create_dir_all(&skills_dir).expect("create skills dir");
        fs::write(skills_dir.join("calendar.md"), "# calendar").expect("write skill file");

        let loaded = load_profile_skills(&dir).expect("load skills");
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].name, "calendar");
        assert_eq!(loaded[0].version, "1");
        assert!(loaded[0].source.contains("calendar.md"));
        assert!(loaded[0].inline_body.is_none());

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn load_all_skills_includes_builtin_without_profile_skills() {
        let dir = temp_dir("all_skills_builtin_only");
        fs::create_dir_all(&dir).expect("create temp root");

        let loaded = load_all_skills(&dir).expect("load all skills");
        assert!(loaded.iter().any(|s| s.name == "planner"));
        assert!(loaded.iter().any(|s| s.source == "builtin:planner"));
        assert!(
            loaded
                .iter()
                .any(|s| s.name == "planner" && s.inline_body.is_some())
        );

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn load_all_skills_profile_overrides_builtin_on_same_name() {
        let dir = temp_dir("all_skills_override");
        let skills_dir = dir.join("skills");
        fs::create_dir_all(&skills_dir).expect("create skills dir");
        fs::write(skills_dir.join("planner.md"), "# local planner")
            .expect("write planner override");

        let loaded = load_all_skills(&dir).expect("load all skills");
        let planner = loaded
            .iter()
            .find(|s| s.name == "planner")
            .expect("planner present");

        assert!(planner.inline_body.is_none());
        assert!(planner.source.contains("planner.md"));

        let _ = fs::remove_dir_all(dir);
    }
}
