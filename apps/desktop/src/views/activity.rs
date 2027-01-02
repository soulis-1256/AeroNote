//! Compact, session-only history for the AI Assistant page.
use aeronote_app::McpAuditEntry;
use chrono::Local;
use gpui::{
    AnimationExt, App, Div, Entity, FontWeight, Hsla, InteractiveElement, ParentElement,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder as _, px,
};

use super::{menu_chevron, motion, orbit_icon, tooltip::OrbitTooltipExt as _};
use crate::store::{AppStore, MCP_ACTIVITY_LIMIT};
use crate::theme::{OrbitTheme, mix_hsla};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Read,
    Edit,
    Blocked,
    Failed,
}

#[derive(Clone, Copy)]
struct ActivityMeta {
    kind: Kind,
    icon: &'static str,
    verb: &'static str,
}

const fn meta(kind: Kind, icon: &'static str, verb: &'static str) -> ActivityMeta {
    ActivityMeta { kind, icon, verb }
}

fn describe(entry: &McpAuditEntry) -> ActivityMeta {
    use Kind::{Blocked, Edit, Failed, Read};
    let tool = entry.tool.as_str();
    if !entry.success {
        return match entry.outcome.as_str() {
            "private_access_denied" | "vault_locked" => {
                meta(Blocked, "lock", "Private note access blocked")
            }
            "access_denied" => meta(
                Blocked,
                "lock",
                match tool {
                    "create_note" => "Note creation blocked",
                    "delete_note" => "Note deletion blocked",
                    "update_note" | "append_to_note" | "patch_note" => "Note edit blocked",
                    "set_tags" => "Tag change blocked",
                    "toggle_pin" => "Pin change blocked",
                    "toggle_done" => "Archive change blocked",
                    "resolve_conflict" => "Conflict resolution blocked",
                    "read_note" | "resource:note_by_id" => "Note access blocked",
                    "list_notes" | "resource:notes" => "Note listing blocked",
                    "search_notes" => "Note search blocked",
                    _ => "Request blocked",
                },
            ),
            "not_found" => meta(Failed, "file", "Note not found"),
            "optimistic_lock_failed" => meta(Failed, "warning", "Note changed before saving"),
            _ => meta(Failed, "warning", "Request failed"),
        };
    }
    match tool {
        "create_note" => meta(Edit, "plus", "Created"),
        "delete_note" => meta(Edit, "trash", "Moved a note to Trash"),
        "toggle_pin" => meta(Edit, "pin", "Changed pin status for"),
        "toggle_done" => meta(Edit, "archive", "Changed archive status for"),
        "set_tags" => meta(Edit, "tag", "Changed tags on"),
        "resolve_conflict" => meta(Edit, "check", "Resolved a conflict in"),
        "update_note" | "append_to_note" | "patch_note" => meta(Edit, "pencil", "Edited"),
        "search_notes" => meta(Read, "search", "Searched notes"),
        "read_note" | "resource:note_by_id" => meta(Read, "eye", "Read"),
        "list_notes" | "resource:notes" => meta(Read, "list", "Listed notes"),
        "list_conflicts" => meta(Read, "tasks", "Checked for conflicts"),
        "resource:tags" => meta(Read, "tag", "Listed tags"),
        "vault_stats" => meta(Read, "info", "Checked vault statistics"),
        _ => meta(Read, "info", "Checked status"),
    }
}

fn label(entry: &McpAuditEntry) -> String {
    let info = describe(entry);
    let mentions_note = (info.kind == Kind::Edit && entry.tool != "delete_note")
        || (info.kind == Kind::Read
            && matches!(entry.tool.as_str(), "read_note" | "resource:note_by_id"));
    if !mentions_note {
        return info.verb.to_owned();
    }
    match entry
        .target
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(name) => format!("{} “{name}”", info.verb),
        None => format!("{} a note", info.verb),
    }
}

fn can_group_reads(a: &McpAuditEntry, b: &McpAuditEntry) -> bool {
    describe(a).kind == Kind::Read
        && b.success
        && a.tool == b.tool
        && a.client == b.client
        && a.target == b.target
}

fn badge(text: String, fg: Hsla, bg: Hsla) -> Div {
    div()
        .flex_none()
        .rounded_full()
        .px(px(9.))
        .py(px(4.))
        .text_size(px(11.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(fg)
        .bg(bg)
        .child(text)
}

fn counts(audit: &[McpAuditEntry]) -> (usize, usize) {
    let (mut edits, mut blocked) = (0, 0);
    for entry in audit {
        match describe(entry).kind {
            Kind::Edit => edits += 1,
            Kind::Blocked => blocked += 1,
            Kind::Read | Kind::Failed => {}
        }
    }
    (edits, blocked)
}

fn header(
    store: &Entity<AppStore>,
    theme: &OrbitTheme,
    compact: bool,
    cx: &App,
) -> impl gpui::IntoElement {
    let state = store.read(cx);
    let audit = &state.mcp_audit;
    let expanded = state.mcp_audit_expanded;
    let (edits, blocked) = counts(audit);
    let edit_label = format!("{edits} {}", if edits == 1 { "edit" } else { "edits" });
    let inline_edits = compact && edits > 0 && blocked > 0;
    let summary = if inline_edits {
        format!("This session · {edit_label}")
    } else {
        match audit.len() {
            1 => "1 request this session".to_owned(),
            MCP_ACTIVITY_LIMIT => format!("Last {MCP_ACTIVITY_LIMIT} requests this session"),
            n => format!("{n} requests this session"),
        }
    };
    let target = store.clone();
    let hover = mix_hsla(theme.panel, theme.accent, 0.07);
    let pressed = mix_hsla(theme.panel, theme.accent, 0.12);
    div()
        .id("mcp-activity")
        .debug_selector(|| "activity-toggle".into())
        .w_full()
        .flex()
        .items_center()
        .px(px(14.))
        .py(px(12.))
        .gap(px(10.))
        .bg(theme.panel)
        .rounded(px(20.))
        .when(expanded, |s| s.rounded_bl(px(6.)).rounded_br(px(6.)))
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .active(move |s| s.bg(pressed))
        .on_click(move |_, _, cx| {
            target.update(cx, |s, cx| {
                s.mcp_audit_expanded = !s.mcp_audit_expanded;
                if s.mcp_audit_expanded {
                    // Scroll to the activity panel (child index 2, after setup and permissions)
                    // so the newest entries come into view without jumping past a long list.
                    s.mcp_scroll.scroll_to_item(2);
                }
                cx.notify();
            });
        })
        .child(
            div()
                .size(px(34.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(12.))
                .bg(theme.select)
                .child(orbit_icon("clock", 18., theme.accent)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .text_size(px(14.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.ink)
                        .child("Recent AI activity"),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(theme.muted)
                        .child(summary),
                ),
        )
        .when(edits > 0 && !inline_edits, |s| {
            s.child(badge(edit_label, theme.accent, theme.select))
        })
        .when(blocked > 0, |s| {
            s.child(badge(
                format!("{blocked} blocked"),
                theme.danger,
                theme.danger_bg,
            ))
        })
        .child(
            div()
                .size(px(28.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(theme.soft)
                .child(menu_chevron("activity-chevron", expanded, theme.ink)),
        )
}

fn timeline(audit: &[McpAuditEntry], theme: &OrbitTheme) -> Div {
    let runs = audit.chunk_by(can_group_reads);
    let today = Local::now().date_naive();
    let mut previous_minute = None;
    let mut body = div()
        .relative()
        .debug_selector(|| "activity-body".into())
        .w_full()
        .flex()
        .flex_col()
        .rounded(px(20.))
        .rounded_tl(px(6.))
        .rounded_tr(px(6.))
        .py(px(8.))
        .px(px(16.))
        .bg(theme.panel)
        .child(
            div()
                .absolute()
                .left(px(30.))
                .top(px(30.))
                .bottom(px(30.))
                .w(px(2.))
                .bg(theme.line),
        );
    for (i, run) in runs.enumerate() {
        let item = &run[0];
        let local = item.timestamp.with_timezone(&Local);
        let minute = local.timestamp().div_euclid(60);
        let show_time = previous_minute.replace(minute) != Some(minute);
        let clock = if local.date_naive() == today {
            "%H:%M"
        } else {
            "%b %-d, %H:%M"
        };
        let time = show_time.then(|| local.format(clock).to_string());
        body = body.child(timeline_row(i, run, time, theme));
    }
    body
}

fn timeline_row(i: usize, run: &[McpAuditEntry], time: Option<String>, theme: &OrbitTheme) -> Div {
    let item = &run[0];
    let info = describe(item);
    let (fg, bg) = match info.kind {
        Kind::Read => (theme.muted, theme.soft),
        Kind::Edit => (theme.accent, theme.select),
        Kind::Blocked | Kind::Failed => (theme.danger, mix_hsla(theme.panel, theme.danger, 0.14)),
    };
    let connection = if item.client.contains("http") {
        "Local web connection"
    } else {
        "Local app"
    };
    let tip = format!(
        "{connection} · {}",
        item.timestamp
            .with_timezone(&Local)
            .format("%b %-d, %H:%M:%S")
    );
    div()
        .w_full()
        .h(px(44.))
        .flex()
        .items_center()
        .gap(px(12.))
        .child(
            div()
                .id(("activity-icon", i))
                .size(px(30.))
                .flex_none()
                .rounded_full()
                .bg(bg)
                .flex()
                .items_center()
                .justify_center()
                .child(orbit_icon(info.icon, 16., fg))
                .orbit_tooltip(tip),
        )
        .child(
            div()
                .min_w_0()
                .flex_1()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(13.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(if info.kind == Kind::Blocked {
                            theme.danger
                        } else {
                            theme.ink
                        })
                        .child(label(item)),
                )
                .when(run.len() > 1, |s| {
                    s.child(
                        badge(format!("×{}", run.len()), theme.muted, theme.soft)
                            .py(px(2.))
                            .px(px(7.)),
                    )
                }),
        )
        .when_some(time, |s, time| {
            s.child(
                div()
                    .flex_none()
                    .text_size(px(12.))
                    .text_color(theme.muted)
                    .child(time),
            )
        })
}

pub(super) fn panel(store: &Entity<AppStore>, theme: &OrbitTheme, compact: bool, cx: &App) -> Div {
    let state = store.read(cx);
    div()
        .flex()
        .flex_col()
        .gap(px(3.))
        .child(header(store, theme, compact, cx))
        .when(state.mcp_audit_expanded, |s| {
            s.child(timeline(&state.mcp_audit, theme).with_animation(
                "activity-timeline-enter",
                motion::entrance(195),
                |el, t| el.relative().top(px(-6.0 * (1.0 - t))).opacity(t),
            ))
        })
}

#[cfg(test)]
mod tests {
    use super::{Kind, McpAuditEntry, can_group_reads, counts, describe, label};

    #[test]
    fn activity_only_groups_matching_reads_and_never_names_denied_targets() {
        let read = McpAuditEntry {
            client: "stdio".into(),
            tool: "read_note".into(),
            timestamp: chrono::Utc::now(),
            target: Some("Trip plan".into()),
            outcome: "ok".into(),
            success: true,
        };
        assert_eq!(label(&read), "Read “Trip plan”");
        assert!(can_group_reads(&read, &read));
        let mut other = read.clone();
        other.target = None;
        assert_eq!(label(&other), "Read a note");
        assert!(!can_group_reads(&read, &other));
        other = read.clone();
        other.client = "http".into();
        assert!(!can_group_reads(&read, &other));
        other.tool = "update_note".into();
        assert_eq!(label(&other), "Edited “Trip plan”");
        assert!(!can_group_reads(&other, &other));
        let edit = other.clone();
        other.success = false;
        other.outcome = "access_denied".into();
        assert_eq!(describe(&other).kind, Kind::Blocked);
        assert_eq!(label(&other), "Note edit blocked");
        other.outcome = "private_access_denied".into();
        assert_eq!(label(&other), "Private note access blocked");
        assert_eq!(counts(&[read, edit, other.clone()]), (1, 1));
        assert!(!can_group_reads(&other, &other));
    }
}
