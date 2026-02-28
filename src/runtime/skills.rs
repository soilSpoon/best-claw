use std::{fs, path::Path};

#[derive(Debug, Clone)]
pub(crate) struct SkillDescriptor {
    pub name: String,
    pub version: String,
    pub source: String,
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
        });
    }

    Ok(skills)
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        time::{SystemTime, UNIX_EPOCH},
    };

    use super::load_profile_skills;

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

        let _ = fs::remove_dir_all(dir);
    }
}
