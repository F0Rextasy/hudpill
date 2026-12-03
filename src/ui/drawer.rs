use crate::protocol::{AgentState, HudSnapshot, SessionInfo};

pub const BASE_PILL_WIDTH: i32 = 476;
pub const BASE_PILL_HEIGHT: i32 = 44;
pub const BASE_ROW_HEIGHT: i32 = 42;
pub const BASE_DRAWER_PAD_BOTTOM: i32 = 10;
pub const MAX_DRAWER_ROWS: usize = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UiRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl UiRect {
    pub fn contains(self, x: i32, y: i32) -> bool {
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DrawerHit {
    ToggleHeader,
    Approve { session: String },
    Deny { session: String },
    Jump { session: String, pid: Option<u32> },
}

#[derive(Debug, Clone)]
#[cfg_attr(not(windows), allow(dead_code))]
pub struct DrawerRowLayout {
    pub session: SessionInfo,
    pub row_rect: UiRect,
    pub approve_btn: Option<UiRect>,
    pub deny_btn: Option<UiRect>,
    pub jump_btn: Option<UiRect>,
    pub text_right: i32,
}

#[derive(Debug, Clone)]
pub struct DrawerLayout {
    pub width: i32,
    pub height: i32,
    pub header_height: i32,
    pub expanded: bool,
    pub rows: Vec<DrawerRowLayout>,
}

pub fn scale_dpi(px: i32, dpi: u32) -> i32 {
    let d = if dpi == 0 { 96 } else { dpi } as i32;
    (px * d + 48) / 96
}

/// Compute DPI-scaled pill + multi-session drawer layout and clickable button rectangles.
pub fn compute_layout(expanded: bool, snap: &HudSnapshot, dpi: u32) -> DrawerLayout {
    let width = scale_dpi(BASE_PILL_WIDTH, dpi);
    let header_height = scale_dpi(BASE_PILL_HEIGHT, dpi);

    if !expanded {
        return DrawerLayout {
            width,
            height: header_height,
            header_height,
            expanded: false,
            rows: Vec::new(),
        };
    }

    let row_h = scale_dpi(BASE_ROW_HEIGHT, dpi);
    let pad_bottom = scale_dpi(BASE_DRAWER_PAD_BOTTOM, dpi);
    let visible_count = snap.sessions.len().min(MAX_DRAWER_ROWS);
    let effective_rows = visible_count.max(1);
    let height = header_height + (effective_rows as i32) * row_h + pad_bottom;

    let pad_x = scale_dpi(14, dpi);
    let btn_gap = scale_dpi(6, dpi);
    let btn_h = scale_dpi(24, dpi);
    let approve_w = scale_dpi(66, dpi);
    let deny_w = scale_dpi(50, dpi);
    let jump_w = scale_dpi(50, dpi);

    let mut rows = Vec::with_capacity(visible_count);
    for (idx, sess) in snap.sessions.iter().take(MAX_DRAWER_ROWS).enumerate() {
        let top = header_height + (idx as i32) * row_h;
        let bottom = top + row_h;
        let btn_top = top + (row_h - btn_h) / 2;
        let btn_bottom = btn_top + btn_h;

        let mut cursor_right = width - pad_x;

        let jump_btn = if sess.pid.is_some() || sess.state == AgentState::NeedsApproval {
            let r = UiRect {
                left: cursor_right - jump_w,
                top: btn_top,
                right: cursor_right,
                bottom: btn_bottom,
            };
            cursor_right = r.left - btn_gap;
            Some(r)
        } else {
            None
        };

        let (approve_btn, deny_btn) = if sess.state == AgentState::NeedsApproval {
            let deny = UiRect {
                left: cursor_right - deny_w,
                top: btn_top,
                right: cursor_right,
                bottom: btn_bottom,
            };
            cursor_right = deny.left - btn_gap;

            let approve = UiRect {
                left: cursor_right - approve_w,
                top: btn_top,
                right: cursor_right,
                bottom: btn_bottom,
            };
            cursor_right = approve.left - btn_gap;
            (Some(approve), Some(deny))
        } else {
            (None, None)
        };

        rows.push(DrawerRowLayout {
            session: sess.clone(),
            row_rect: UiRect {
                left: pad_x,
                top,
                right: width - pad_x,
                bottom,
            },
            approve_btn,
            deny_btn,
            jump_btn,
            text_right: cursor_right,
        });
    }

    DrawerLayout {
        width,
        height,
        header_height,
        expanded: true,
        rows,
    }
}

/// Hit-test a client-coordinate click `(x, y)` against the header and drawer buttons.
pub fn hit_test(x: i32, y: i32, layout: &DrawerLayout) -> Option<DrawerHit> {
    if y < 0 || x < 0 || x >= layout.width || y >= layout.height {
        return None;
    }
    if y < layout.header_height {
        return Some(DrawerHit::ToggleHeader);
    }
    if !layout.expanded {
        return None;
    }
    for row in &layout.rows {
        if let Some(r) = row.approve_btn {
            if r.contains(x, y) {
                return Some(DrawerHit::Approve {
                    session: row.session.session.clone(),
                });
            }
        }
        if let Some(r) = row.deny_btn {
            if r.contains(x, y) {
                return Some(DrawerHit::Deny {
                    session: row.session.session.clone(),
                });
            }
        }
        if let Some(r) = row.jump_btn {
            if r.contains(x, y) {
                return Some(DrawerHit::Jump {
                    session: row.session.session.clone(),
                    pid: row.session.pid,
                });
            }
        }
        if row.row_rect.contains(x, y) && row.session.pid.is_some() {
            return Some(DrawerHit::Jump {
                session: row.session.session.clone(),
                pid: row.session.pid,
            });
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::AgentEvent;
    use crate::state::HudState;

    fn mk_event(session: &str, state: AgentState, pid: Option<u32>) -> AgentEvent {
        AgentEvent {
            agent: "claude".into(),
            session: session.into(),
            state,
            repo: Some("hudpill".into()),
            tool: Some("Bash".into()),
            msg: Some("cargo test".into()),
            tokens_in: 0,
            tokens_out: 0,
            cost_usd: 0.0,
            pid,
            cumulative_usage: false,
        }
    }

    #[test]
    fn drawer_collapsed_and_expanded_layout_and_hit_testing() {
        let mut hud = HudState::default();
        hud.apply_event(mk_event("s-approve", AgentState::NeedsApproval, Some(4242)));
        hud.apply_event(mk_event("s-think", AgentState::Thinking, Some(5151)));
        let snap = hud.snapshot();

        let collapsed = compute_layout(false, &snap, 96);
        assert_eq!(collapsed.height, BASE_PILL_HEIGHT);
        assert!(collapsed.rows.is_empty());
        assert_eq!(hit_test(40, 20, &collapsed), Some(DrawerHit::ToggleHeader));

        let expanded = compute_layout(true, &snap, 96);
        assert!(expanded.height > BASE_PILL_HEIGHT);
        assert_eq!(expanded.rows.len(), 2);

        // First row is NeedsApproval: must expose Approve, Deny, and Jump buttons
        let r0 = &expanded.rows[0];
        let approve = r0.approve_btn.expect("approve button");
        let deny = r0.deny_btn.expect("deny button");
        let jump = r0.jump_btn.expect("jump button");

        assert_eq!(
            hit_test(approve.left + 5, approve.top + 5, &expanded),
            Some(DrawerHit::Approve {
                session: "s-approve".into()
            })
        );
        assert_eq!(
            hit_test(deny.left + 5, deny.top + 5, &expanded),
            Some(DrawerHit::Deny {
                session: "s-approve".into()
            })
        );
        assert_eq!(
            hit_test(jump.left + 5, jump.top + 5, &expanded),
            Some(DrawerHit::Jump {
                session: "s-approve".into(),
                pid: Some(4242)
            })
        );

        // Second row is Thinking: no Approve/Deny buttons, only Jump
        let r1 = &expanded.rows[1];
        assert!(r1.approve_btn.is_none());
        assert!(r1.deny_btn.is_none());
        let jump1 = r1.jump_btn.expect("jump button on thinking row");
        assert_eq!(
            hit_test(jump1.left + 4, jump1.top + 4, &expanded),
            Some(DrawerHit::Jump {
                session: "s-think".into(),
                pid: Some(5151)
            })
        );

        // DPI scaling at 144 DPI (150%)
        let scaled = compute_layout(true, &snap, 144);
        assert_eq!(scaled.width, scale_dpi(BASE_PILL_WIDTH, 144));
        assert!(scaled.height > expanded.height);
    }

    #[test]
    fn drawer_caps_visible_rows_at_max_drawer_rows() {
        let mut hud = HudState::default();
        for i in 0..10 {
            hud.apply_event(mk_event(
                &format!("sess-{}", i),
                AgentState::Thinking,
                Some(1000 + i),
            ));
        }
        let layout = compute_layout(true, &hud.snapshot(), 96);
        assert_eq!(layout.rows.len(), MAX_DRAWER_ROWS);
    }
}
