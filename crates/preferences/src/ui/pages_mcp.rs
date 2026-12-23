//! Preferences Page 7: MCP, the list of servers and the subpage that adds or edits one.

use boxxy_core_widgets::{
    BoxedEntryRow, BoxxySelect, PillCtaButton, Placement, SelectOption, TactileTone,
};
use boxxy_mcp::config::{McpServerConfig, McpTransport};
use rune::{El, TextEdit, row};
use rune_kit::Kit;

use crate::ui::controls::{
    boxxy_switch, pref_action_row, pref_control_row, pref_group, pref_group_with_desc,
    pref_icon_button, pref_info_row, pref_switch_row,
};
use crate::ui::mcp_editor::McpEditorFields;
use crate::ui::page::{PrefPage, PrefRow};
use crate::ui::{
    PreferencesAction, PreferencesLiveControls, PreferencesSubpage, PreferencesUiState,
};

#[must_use]
pub fn mcp_page<S, L>(
    state: &PreferencesUiState,
    controls: &PreferencesLiveControls,
    kit: &Kit,
    layer: &mut Vec<El>,
    get_controls: Option<L>,
    on_action: impl Fn(&mut S, PreferencesAction) + Clone + 'static,
) -> PrefPage
where
    S: 'static,
    L: for<'a> Fn(&'a mut S) -> &'a mut PreferencesLiveControls + Clone + 'static,
{
    if let PreferencesSubpage::McpEditor { index } = state.subpage
        && let Some(lens) = get_controls
    {
        return editor_page(index, &controls.mcp_editor, kit, layer, lens, on_action);
    }

    let servers = &state.settings.mcp_servers;
    let mut rows: Vec<PrefRow> = servers
        .iter()
        .enumerate()
        .map(|(index, server)| server_row(servers, index, server, kit, &on_action))
        .collect();
    if rows.is_empty() {
        rows.push(pref_info_row(
            "No MCP Servers Configured",
            Some("Servers you add show up here."),
            "0 servers",
            kit,
        ));
    }

    PrefPage::new(14.0)
        .child(pref_group_with_desc(
            "Model Context Protocol (MCP)",
            Some("Connect external tools to your AI agents."),
            vec![
                pref_action_row(
                    "pref-mcp-add",
                    "Add MCP Server",
                    Some("Configure a local Stdio or remote HTTP MCP server."),
                    "+ Add Server",
                    TactileTone::Suggested,
                    kit,
                    move |st: &mut S| on_action(st, open_editor(None)),
                )
                .keywords(
                    "servers model context protocol external tools inline deferred discovery",
                ),
            ],
        ))
        .child(pref_group("Configured Servers", rows))
}

const fn open_editor(index: Option<usize>) -> PreferencesAction {
    PreferencesAction::SetSubpage(PreferencesSubpage::McpEditor { index })
}

fn subtitle(server: &McpServerConfig) -> String {
    let mut subtitle = match &server.transport {
        McpTransport::Stdio { command, .. } => format!("Stdio: {command}"),
        McpTransport::Http { url, .. } => format!("HTTP: {url}"),
    };
    if server.always_inline {
        subtitle.push_str(" · Always Inline");
    }
    subtitle
}

fn server_row<S: 'static>(
    servers: &[McpServerConfig],
    index: usize,
    server: &McpServerConfig,
    kit: &Kit,
    on_action: &(impl Fn(&mut S, PreferencesAction) + Clone + 'static),
) -> PrefRow {
    let name = &server.name;
    // By name, so that the rows below a removed one stay themselves. Only a `settings.json`
    // written by hand can repeat a name.
    let same_name = servers[..index].iter().filter(|s| s.name == *name).count();
    let key = format!("pref-mcp-{name}-{same_name}");

    let on_toggle = on_action.clone();
    let on_edit = on_action.clone();
    let on_remove = on_action.clone();
    let controls = row()
        .items_center()
        .gap(6.0)
        .child(boxxy_switch(
            &format!("pref-mcp-en-{index}"),
            server.enabled,
            name,
            kit,
            move |st: &mut S| on_toggle(st, PreferencesAction::ToggleMcpServerEnabled(index)),
        ))
        .child(
            pref_icon_button(
                &format!("pref-mcp-edit-{index}"),
                "boxxy-document-edit-symbolic",
                &format!("Edit {name}"),
                false,
                kit,
            )
            .on_press(move |st: &mut S| on_edit(st, open_editor(Some(index)))),
        )
        .child(
            pref_icon_button(
                &format!("pref-mcp-remove-{index}"),
                "boxxy-user-trash-symbolic",
                &format!("Remove {name}"),
                true,
                kit,
            )
            .on_press(move |st: &mut S| on_remove(st, PreferencesAction::RemoveMcpServer(index))),
        );
    pref_control_row(name, Some(&subtitle(server)), controls, kit)
        .map(|el| el.key(key))
        .keywords("mcp tools")
}

fn editor_page<S, L>(
    index: Option<usize>,
    fields: &McpEditorFields,
    kit: &Kit,
    layer: &mut Vec<El>,
    lens: L,
    on_action: impl Fn(&mut S, PreferencesAction) + Clone + 'static,
) -> PrefPage
where
    S: 'static,
    L: for<'a> Fn(&'a mut S) -> &'a mut PreferencesLiveControls + Clone + 'static,
{
    let entry = |key: &str,
                 title: &str,
                 edit: &TextEdit,
                 valid: bool,
                 pick: fn(&mut McpEditorFields) -> &mut TextEdit| {
        let lens = lens.clone();
        PrefRow::new(
            BoxedEntryRow::new(key, title, edit, move |st: &mut S| {
                pick(&mut lens(st).mcp_editor)
            })
            .invalid(fields.show_errors && !valid)
            .build(kit),
            title,
        )
    };

    let open_lens = lens.clone();
    let choose_lens = lens.clone();
    let transport = BoxxySelect::options(
        "pref-mcp-transport",
        [
            SelectOption::new("stdio", "Stdio (Command)"),
            SelectOption::new("http", "HTTP (Streamable)"),
        ],
    )
    .label("Transport")
    .flat()
    .current(Some(if fields.is_http { "http" } else { "stdio" }))
    .placement(Placement::BottomEnd)
    .open_state(&fields.transport_select, move |st: &mut S| {
        &mut open_lens(st).mcp_editor.transport_select
    })
    .on_choose(move |st: &mut S, id, _| {
        let fields = &mut choose_lens(st).mcp_editor;
        fields.is_http = id == "http";
        fields.show_errors = false;
    })
    .build(kit, layer);

    let target = if fields.is_http {
        pref_group(
            "HTTP Configuration",
            vec![
                entry(
                    "pref-mcp-url",
                    "URL (http:// or https://)",
                    &fields.url,
                    fields.is_target_valid(),
                    |f| &mut f.url,
                ),
                entry(
                    "pref-mcp-headers",
                    "Headers (optional, KEY=VAL,...)",
                    &fields.headers,
                    true,
                    |f| &mut f.headers,
                ),
            ],
        )
    } else {
        pref_group(
            "Stdio Configuration",
            vec![
                entry(
                    "pref-mcp-command",
                    "Command",
                    &fields.command,
                    fields.is_target_valid(),
                    |f| &mut f.command,
                ),
                entry(
                    "pref-mcp-args",
                    "Args (comma-separated)",
                    &fields.args,
                    true,
                    |f| &mut f.args,
                ),
                entry(
                    "pref-mcp-env",
                    "Env (optional, KEY=VAL,...)",
                    &fields.env,
                    true,
                    |f| &mut f.env,
                ),
            ],
        )
    };

    let inline_lens = lens.clone();
    let discovery = pref_group(
        "Tool Discovery",
        vec![pref_switch_row(
            "pref-mcp-always-inline",
            "Always Inline Tools",
            Some(
                "Keep this server's tool schemas loaded on every turn instead of discovering them on demand when multiple MCP servers are connected.",
            ),
            fields.always_inline,
            kit,
            move |st: &mut S| {
                let fields = &mut inline_lens(st).mcp_editor;
                fields.always_inline = !fields.always_inline;
            },
        )],
    );

    PrefPage::new(22.0)
        .key("pref-mcp-editor-subpage")
        .child(pref_group_with_desc(
            "Server and Transport",
            Some("Configure a Model Context Protocol endpoint."),
            vec![
                entry(
                    "pref-mcp-name",
                    "Name",
                    &fields.name,
                    fields.is_name_valid(),
                    |f| &mut f.name,
                ),
                pref_control_row("Transport", None, transport, kit),
            ],
        ))
        .child(target)
        .child(discovery)
        .footer(editor_buttons(index, kit, lens, on_action))
}

fn editor_buttons<S, L>(
    index: Option<usize>,
    kit: &Kit,
    lens: L,
    on_action: impl Fn(&mut S, PreferencesAction) + Clone + 'static,
) -> El
where
    S: 'static,
    L: for<'a> Fn(&'a mut S) -> &'a mut PreferencesLiveControls + Clone + 'static,
{
    let on_cancel = on_action.clone();
    row()
        .w_full()
        .justify_end()
        .items_center()
        .gap(12.0)
        .pb(12.0)
        .child(
            PillCtaButton::new("pref-mcp-cancel", "Cancel")
                .tone(TactileTone::Default)
                .build(kit)
                .on_press(move |st: &mut S| {
                    on_cancel(st, PreferencesAction::SetSubpage(PreferencesSubpage::None));
                }),
        )
        .child(
            PillCtaButton::new("pref-mcp-save", "Save Server")
                .tone(TactileTone::Suggested)
                .build(kit)
                .on_press(move |st: &mut S| {
                    let fields = &mut lens(st).mcp_editor;
                    let action = match fields.draft(index) {
                        Ok(draft) => PreferencesAction::SaveMcpServer(draft),
                        Err(missing) => {
                            fields.show_errors = true;
                            PreferencesAction::ShowToast(missing.to_string())
                        }
                    };
                    on_action(st, action);
                }),
        )
}
