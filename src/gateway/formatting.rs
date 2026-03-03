use crate::kernel::conversation::ConversationTurnResult;

pub(super) fn escape_html(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

pub(super) fn render_telegram_html(text: &str) -> String {
    let escaped = escape_html(text);
    let chars: Vec<char> = escaped.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    let mut strong = false;
    while i < chars.len() {
        if i + 1 < chars.len() && chars[i] == '*' && chars[i + 1] == '*' {
            if strong {
                out.push_str("</b>");
            } else {
                out.push_str("<b>");
            }
            strong = !strong;
            i += 2;
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    if strong {
        out.push_str("</b>");
    }
    out
}

pub(super) fn format_gateway_started_log(
    provider_name: &str,
    model: &str,
    channel_name: &str,
) -> String {
    format!("gateway started (provider: {provider_name}, model: {model}, channel: {channel_name})")
}

pub(super) fn format_unknown_control_command(command: &str) -> String {
    format!(
        "unknown command: {command} (use: pending list | pairing list | pairing approve <code> | model set <name> | auth | status | skills add-template <name> | skills pending | skills approve <code>)"
    )
}

pub(super) fn parse_sender_id(sender_text_id: &str) -> Option<i64> {
    sender_text_id.parse::<i64>().ok()
}

pub(super) enum OutgoingTelegramMessage {
    Plain(String),
    Html(String),
}

pub(super) fn collect_outgoing_messages(
    result: ConversationTurnResult,
) -> Vec<OutgoingTelegramMessage> {
    if result.blocked {
        return result
            .user_notice
            .into_iter()
            .map(OutgoingTelegramMessage::Plain)
            .collect();
    }

    let mut messages = Vec::new();
    if let Some(notice) = result.compaction_notice {
        messages.push(OutgoingTelegramMessage::Html(render_telegram_html(&notice)));
    }
    if let Some(reply) = result.reply {
        messages.push(OutgoingTelegramMessage::Html(render_telegram_html(&reply)));
    }
    messages
}
