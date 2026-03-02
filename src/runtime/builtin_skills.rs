use crate::runtime::skills::SkillDescriptor;

pub(crate) fn load_builtin_skills() -> Vec<SkillDescriptor> {
    vec![
        SkillDescriptor {
            name: "planner".to_string(),
            version: "1".to_string(),
            source: "builtin:planner".to_string(),
            inline_body: Some(include_str!("builtin_skills/planner.md").to_string()),
        },
        SkillDescriptor {
            name: "scrapling".to_string(),
            version: "1".to_string(),
            source: "builtin:scrapling".to_string(),
            inline_body: Some(include_str!("builtin_skills/scrapling.md").to_string()),
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::load_builtin_skills;

    #[test]
    fn load_builtin_skills_returns_inline_entries() {
        let skills = load_builtin_skills();
        assert!(skills.iter().any(|s| s.name == "planner"));
        assert!(skills.iter().any(|s| s.name == "scrapling"));
        assert!(skills.iter().all(|s| s.source.starts_with("builtin:")));
        assert!(skills.iter().all(|s| s.inline_body.is_some()));
    }
}
