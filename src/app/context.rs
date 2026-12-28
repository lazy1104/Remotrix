use super::*;

pub(crate) fn init_ctx_mirrors() -> CtxMirrors {
    let mut mirrors: CtxMirrors = HashMap::new();
    for target in [
        CtxTarget::Search,
        CtxTarget::AddOut,
        CtxTarget::SettingsCustomTracker,
    ] {
        mirrors.insert(target, Rc::new(RefCell::new(CtxCursor::default())));
    }
    for field in [
        AddField::Out,
        AddField::UserAgent,
        AddField::HttpUser,
        AddField::HttpPasswd,
        AddField::Referer,
        AddField::Cookie,
        AddField::ProxyServer,
        AddField::ProxyUsername,
        AddField::ProxyPassword,
    ] {
        mirrors.insert(
            CtxTarget::AddAdvanced(field),
            Rc::new(RefCell::new(CtxCursor::default())),
        );
        mirrors.insert(
            CtxTarget::DetailsAdvanced(field),
            Rc::new(RefCell::new(CtxCursor::default())),
        );
    }
    mirrors
}

pub(crate) fn ctx_value(state: &Remotrix, target: CtxTarget) -> &str {
    match target {
        CtxTarget::Search => &state.search_query,
        CtxTarget::AddOut => &state.add_dialog.out,
        CtxTarget::AddAdvanced(field) => match field {
            AddField::Out => &state.add_dialog.out,
            AddField::UserAgent => &state.add_dialog.user_agent,
            AddField::HttpUser => &state.add_dialog.http_user,
            AddField::HttpPasswd => &state.add_dialog.http_passwd,
            AddField::Referer => &state.add_dialog.referer,
            AddField::Cookie => &state.add_dialog.cookie,
            AddField::ProxyServer => &state.add_dialog.proxy_server,
            AddField::ProxyUsername => &state.add_dialog.proxy_username,
            AddField::ProxyPassword => &state.add_dialog.proxy_password,
        },
        CtxTarget::DetailsAdvanced(field) => match field {
            AddField::UserAgent => &state.details.user_agent,
            AddField::HttpUser => &state.details.http_user,
            AddField::HttpPasswd => &state.details.http_passwd,
            AddField::Referer => &state.details.referer,
            AddField::Cookie => &state.details.cookie,
            AddField::ProxyServer => &state.details.proxy_server,
            AddField::ProxyUsername => &state.details.proxy_username,
            AddField::ProxyPassword => &state.details.proxy_password,
            AddField::Out => "",
        },
        CtxTarget::SettingsCustomTracker => &state.settings_ui.custom_tracker_input,
        CtxTarget::AddUrl | CtxTarget::SettingsUa | CtxTarget::SettingsBtTracker => "",
    }
}

pub(crate) fn ctx_cur(state: &Remotrix, target: CtxTarget) -> Option<CtxCursor> {
    state.input_cursors.get(&target).map(|c| *c.borrow())
}

pub(crate) fn ctx_paste_message(state: &Remotrix, target: CtxTarget, text: String) -> Message {
    match target {
        CtxTarget::AddUrl => Message::Add(AddMsg::UrlEditor(text_editor::Action::Edit(
            text_editor::Edit::Paste(Arc::new(text)),
        ))),
        CtxTarget::SettingsUa => Message::Settings(SettingsMsg::UaEditor(
            text_editor::Action::Edit(text_editor::Edit::Paste(Arc::new(text))),
        )),
        CtxTarget::SettingsBtTracker => Message::Settings(SettingsMsg::BtTrackerEditor(
            text_editor::Action::Edit(text_editor::Edit::Paste(Arc::new(text))),
        )),
        single => {
            let old = ctx_value(state, single);
            let (merged, new_caret) = match ctx_cur(state, single) {
                Some(cur) => ctx_menu::merge_paste(old, &cur, &text),
                None => (format!("{old}{text}"), old.len() + text.len()),
            };
            if let Some(c) = state.input_cursors.get(&single) {
                c.borrow_mut().pending_caret = Some((new_caret, merged.len()));
            }
            match single {
                CtxTarget::Search => Message::Sort(SortMsg::SearchChanged(merged)),
                CtxTarget::AddOut => Message::Add(AddMsg::AddFieldChanged(AddField::Out, merged)),
                CtxTarget::AddAdvanced(field) => {
                    Message::Add(AddMsg::AddFieldChanged(field, merged))
                }
                CtxTarget::DetailsAdvanced(field) => {
                    Message::Task(TaskMsg::DetailsAdvancedFieldChanged(field, merged))
                }
                CtxTarget::SettingsCustomTracker => {
                    Message::Settings(SettingsMsg::TrackerCustomInputChanged(merged))
                }
                CtxTarget::AddUrl | CtxTarget::SettingsUa | CtxTarget::SettingsBtTracker => {
                    unreachable!()
                }
            }
        }
    }
}

pub(crate) fn pill_to_index(state: &mut Remotrix, index: usize) {
    state
        .filter_pill
        .set_target(index as f32 * crate::ui::dims::FILTER_STEP);
}

pub(crate) fn set_page(state: &mut Remotrix, page: Page) {
    if state.page != page {
        state.page = page;
        let index = match page {
            Page::Tasks => state.task_filter.index(),
            Page::Settings => state.settings_cat.index(),
        };
        state
            .filter_pill
            .settle_at(index as f32 * crate::ui::dims::FILTER_STEP);
    }
}
