pub(crate) fn compose_profile_system_prompt(
    agents: &str,
    soul: &str,
    user: &str,
    identity: &str,
) -> String {
    format!(
        "# Profile Context\n\n## AGENTS\n{agents}\n\n## SOUL\n{soul}\n\n## USER\n{user}\n\n## IDENTITY\n{identity}"
    )
}

pub(crate) fn compose_turn_input(
    sender_id: i64,
    chat_id: &str,
    dm_policy: &str,
    text: &str,
) -> String {
    format!(
        "[turn_context]\nsender_id={sender_id}\nchat_id={chat_id}\ndm_policy={dm_policy}\n[/turn_context]\n\n[message]\n{text}"
    )
}
