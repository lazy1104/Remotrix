use super::*;

pub(crate) fn check_updates(state: &mut Remotrix, startup: bool, manual: bool) -> Task<Message> {
    if state.engine_ui.update_check_in_flight {
        return Task::none();
    }
    if state.engine_ui.aria2_version.is_none() {
        return Task::none();
    }
    if state.settings.update != state.applied_settings.update {
        return Task::none();
    }
    let now_ms = chrono::Local::now().timestamp_millis();
    if !manual {
        if !state.settings.update.enabled {
            return Task::none();
        }
        if !state.settings.update.check_due(startup, now_ms) {
            return Task::none();
        }
    }
    state.engine_ui.update_check_in_flight = true;
    state.settings.update.last_check_time = Some(now_ms);
    state.applied_settings.update.last_check_time = Some(now_ms);
    config::save(&state.applied_settings);

    let scope = state.settings.update.scope;
    let silent_scope = state.settings.update.silent_update_scope;
    let beta = state.settings.update.beta_channel;
    let aria2_downloading = state.engine_ui.aria2_downloading;
    let proxy = state.settings.aria2.all_proxy_value();
    let app_current = crate::app_updater::current_app_version().to_string();
    let engine_current = crate::aria2_fetcher::installed_version().unwrap_or_default();
    let slug = crate::updater::platform_slug();
    let app_kind = crate::app_updater::detect_install_kind();
    let timeout_msg = state.fluent.get(Tr::UpdateCheckTimeout);
    let app_download_dir = state.settings.download_dir.clone();
    tracing::info!(
        manual,
        scope = ?scope,
        silent_scope = ?silent_scope,
        beta,
        app_current = %app_current,
        engine_current = %engine_current,
        "update check started"
    );

    let pending_restart_engine = !aria2_downloading
        && scope.covers("aria2-next")
        && crate::config::aria2_bin_dir()
            .map(|d| crate::aria2_fetcher::pending_update(&d).is_some())
            .unwrap_or(false);
    let pending_app_update = if scope.covers("remotrix") {
        crate::app_updater::find_pending_app_update(Some(&app_download_dir))
    } else {
        None
    };
    let pending_app_update_owned = pending_app_update.clone();

    Task::perform(
        async move {
            let fetched = tokio::time::timeout(Duration::from_secs(30), async {
                let mut offers = Vec::new();
                let mut silent_applied = Vec::new();
                let mut errors = Vec::new();

                if !aria2_downloading && scope.covers("aria2-next") && !pending_restart_engine {
                    match crate::updater::fetch_latest_release(
                        "AnInsomniacy/aria2-next",
                        "aria2-next",
                        slug,
                        false,
                        proxy.clone(),
                        false,
                    )
                    .await
                    {
                        Ok(latest) => {
                            tracing::info!(
                                component = "aria2-next",
                                latest = %latest.version,
                                current = %engine_current,
                                "release fetched"
                            );
                            if crate::updater::version_gt(&latest.version, &engine_current) {
                                let settings = crate::config::load();
                                if !settings.update.is_skipped("aria2-next", &latest.version) {
                                    let offer = crate::ui::update_dialog::UpdateOffer {
                                        component: crate::ui::update_dialog::UpdateComponent::Aria2,
                                        current: engine_current.clone(),
                                        latest: latest.version.clone(),
                                        changelog: String::new(),
                                        download_url: latest.download_url.clone(),
                                        sha256: None,
                                        asset_name: latest.asset_name.clone(),
                                    };
                                    if silent_scope.covers("aria2-next") {
                                        silent_applied.push(offer);
                                    } else {
                                        offers.push(offer);
                                    }
                                }
                            }
                        }
                        Err(e) => {
                            tracing::warn!(component = "aria2-next", error = %e, "release fetch failed");
                            errors.push(format!("aria2-next: {e}"))
                        }
                    }
                }

                if scope.covers("remotrix") && pending_app_update_owned.is_none() {
                    let kind = app_kind;
                    match crate::updater::fetch_latest_asset(
                        crate::updater::APP_REPO,
                        move |name| kind.asset_matches(name),
                        false,
                        proxy.clone(),
                        beta,
                    )
                    .await
                    {
                        Ok(latest) => {
                            tracing::info!(
                                component = "remotrix",
                                latest = %latest.version,
                                current = %app_current,
                                "release fetched"
                            );
                            if crate::updater::version_gt(&latest.version, &app_current) {
                                let offer = crate::ui::update_dialog::UpdateOffer {
                                    component: crate::ui::update_dialog::UpdateComponent::App,
                                    current: app_current.clone(),
                                    latest: latest.version.clone(),
                                    changelog: String::new(),
                                    download_url: latest.download_url.clone(),
                                    sha256: None,
                                    asset_name: latest.asset_name.clone(),
                                };
                                if silent_scope.covers("remotrix") {
                                    silent_applied.push(offer);
                                } else {
                                    offers.push(offer);
                                }
                            }
                        }
                        Err(e) => {
                            tracing::warn!(component = "remotrix", error = %e, "release fetch failed");
                            errors.push(format!("remotrix: {e}"))
                        }
                    }
                }

                (
                    offers,
                    silent_applied,
                    errors,
                    pending_restart_engine,
                    pending_app_update_owned,
                )
            })
            .await;

            match fetched {
                Ok((
                    offers,
                    silent_applied,
                    errors,
                    pending_restart_engine,
                    pending_app_update,
                )) => Message::Settings(SettingsMsg::UpdateResult {
                    offers,
                    silent_applied,
                    errors,
                    pending_restart_engine,
                    pending_app_update,
                }),
                Err(_) => Message::Settings(SettingsMsg::UpdateResult {
                    offers: Vec::new(),
                    silent_applied: Vec::new(),
                    errors: vec![timeout_msg],
                    pending_restart_engine,
                    pending_app_update,
                }),
            }
        },
        std::convert::identity,
    )
}

pub(crate) fn changelog_fetch_task(state: &Remotrix, tab: usize) -> Task<Message> {
    let Some(dialog) = &state.update_dialog else {
        return Task::none();
    };
    let Some(offer) = dialog.offers.get(tab) else {
        return Task::none();
    };
    let current = offer.current.clone();
    let proxy = state.settings.aria2.all_proxy_value();
    let beta = state.settings.update.beta_channel;
    let task: std::pin::Pin<
        Box<
            dyn std::future::Future<Output = Result<Vec<crate::updater::ReleaseInfo>, String>>
                + Send,
        >,
    > = match offer.component {
        crate::ui::update_dialog::UpdateComponent::App => {
            let kind = crate::app_updater::detect_install_kind();
            Box::pin(crate::updater::fetch_changelog(
                crate::updater::APP_REPO,
                current,
                move |name, _| kind.asset_matches(name),
                proxy,
                beta,
            ))
        }
        crate::ui::update_dialog::UpdateComponent::Aria2 => {
            let slug = crate::updater::platform_slug();
            Box::pin(crate::updater::fetch_changelog(
                "AnInsomniacy/aria2-next",
                current,
                move |name, version| name == format!("aria2-next-{version}-{slug}"),
                proxy,
                false,
            ))
        }
    };
    Task::perform(task, move |r| {
        Message::Settings(SettingsMsg::UpdateChangelogLoaded { tab, releases: r })
    })
}

pub(crate) fn concat_changelog(rels: &[crate::updater::ReleaseInfo]) -> String {
    let mut parts = Vec::new();
    for rel in rels {
        let mut block = format!("v{}", rel.version);
        if !rel.notes.trim().is_empty() {
            block.push_str("\n\n");
            block.push_str(rel.notes.trim_end());
        }
        parts.push(block);
    }
    parts.join("\n\n---\n\n")
}

pub(crate) fn send_download_aria2_update(
    state: &mut Remotrix,
    offer: &crate::ui::update_dialog::UpdateOffer,
    silent: bool,
) {
    state.engine_ui.aria2_download_silent = silent;
    state.engine_ui.aria2_downloading = true;
    state.engine_ui.aria2_downloading_version = Some(offer.latest.clone());
    state.engine_ui.aria2_download_progress = None;
    if !silent {
        spawn_toast(
            state,
            ToastGroup::Engine,
            ToastKind::Normal,
            state.fluent.get(Tr::UpdateDownloading),
            Some(Duration::from_secs(4)),
            false,
        );
        send_system_notification(
            state,
            state.fluent.get(Tr::Aria2UpdateStartingTitle),
            state.fluent.get(Tr::Aria2UpdateStartingBody),
            vec![],
            crate::notify::NotifyAction::ActivateWindow,
        );
    }
    let _ = state.handle.cmd_tx.send(EngineCmd::DownloadAria2Update {
        version: offer.latest.clone(),
        asset_name: offer.asset_name.clone(),
        download_url: offer.download_url.clone(),
        sha256: offer.sha256.clone(),
    });
}

pub(crate) fn start_tracker_fetch(state: &mut Remotrix, urls: Vec<String>) -> Task<Message> {
    state.settings_ui.syncing_trackers = true;
    let id = spawn_toast(
        state,
        ToastGroup::Tracker,
        ToastKind::Normal,
        state.fluent.get(Tr::BtTrackerSyncing),
        None,
        true,
    );
    state.settings_ui.tracker_sync_toast_id = Some(id);
    let proxy = state.settings.aria2.all_proxy_value();
    let fetch = Task::perform(
        async move { crate::trackers::fetch_sources(&urls, proxy).await },
        |(fetched, failures)| Message::Settings(SettingsMsg::TrackersSynced { fetched, failures }),
    );
    const SYNC_TIMEOUT: Duration = Duration::from_secs(30);
    let timeout = Task::perform(
        async move {
            tokio::time::sleep(SYNC_TIMEOUT).await;
        },
        |_| Message::Settings(SettingsMsg::TrackerSyncTimedOut),
    );
    Task::batch([fetch, timeout])
}
