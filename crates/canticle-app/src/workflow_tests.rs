use super::*;

struct Scratch(std::path::PathBuf);
impl Scratch {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("freeshow-workflow-{}", uid()));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
    fn paths(&self) -> DataPaths {
        DataPaths {
            config_dir: self.0.clone(),
            data_dir: self.0.clone(),
        }
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn app_with_show() -> (Scratch, CanticleApp, String) {
    let scratch = Scratch::new();
    let paths = scratch.paths();
    library_actions::initialize(&paths).unwrap();
    let (id, name) = library_actions::create_show(&paths, "Worship").unwrap();
    let (_, mut show) = canticle_store::load_show(&paths.shows_dir(), &name).unwrap();
    let cursor = canticle_model::LayoutCursor::new(&show).unwrap();
    let original = cursor.layout(&show).unwrap().slides[0].clone();
    let mut next = show.slides[&original.id].clone();
    next.items[0].lines.as_mut().unwrap()[0].text[0].value = "Second slide".into();
    show.slides.insert("second".into(), next);
    let mut reference = original;
    reference.id = "second".into();
    show.layouts
        .get_mut(&cursor.layout_id)
        .unwrap()
        .slides
        .push(reference);
    canticle_store::save_show(&paths.shows_dir(), &id, &name, &show).unwrap();
    let mut app = CanticleApp::with_config(Some(&scratch.0), false);
    let viewport = egui::ViewportId::from_hash_of("workflow-output");
    app.outputs.push(OutputWindow::blank(viewport));
    (scratch, app, id)
}

#[test]
fn assignment_uses_current_slide_and_reimport_does_not_retarget_output() {
    let (scratch, mut app, id) = app_with_show();
    app.goto_slide(1);
    app.assign_output_source(0, app.selected);
    assert_eq!(app.outputs[0].slide_index, Some(1));
    assert_eq!(app.outputs[0].text, "Second slide");
    library_actions::create_show(&scratch.paths(), "Alphabetically earlier").unwrap();
    app.refresh_listings().unwrap();
    assert_eq!(app.listings[app.selected.unwrap()].id, id);
    assert_eq!(app.outputs[0].source.as_deref(), Some(id.as_str()));
}

#[test]
fn dropping_a_songselect_file_imports_and_links_the_plan_item() {
    let scratch = Scratch::new();
    let paths = scratch.paths();
    library_actions::initialize(&paths).unwrap();
    let plan = library_actions::create_plan(&paths, "Sunday").unwrap();
    let item = library_actions::add_plan_entry(
        &paths,
        &plan,
        library_actions::NewPlanEntry::Placeholder("Opening song"),
        None,
    )
    .unwrap();
    let path = scratch.0.join("Amazing Grace.USR");
    std::fs::write(
        &path,
        "[File]\nType=SongSelect Import File\n[S A1234567]\nTitle=Amazing Grace\nAuthor=John Newton\nCopyright=Public Domain\nFields=Verse 1\nWords=Amazing grace, how sweet the sound/nThat saved a wretch like me",
    )
    .unwrap();
    let mut app = CanticleApp::with_config(Some(&scratch.0), false);
    app.apply_plan_action(&plan, plan_panel::PlanAction::ImportInto(item, path));

    let entry = &app.projects.as_ref().unwrap().projects[&plan].shows[item];
    assert!(!entry.is_placeholder());
    let show = app
        .listings
        .iter()
        .find(|show| show.id == entry.show_ref.id)
        .unwrap();
    let (_, stored) = canticle_store::load_show(&paths.shows_dir(), &show.name).unwrap();
    assert_eq!(stored.meta.ccli.as_deref(), Some("1234567"));
    assert_eq!(stored.category.as_deref(), Some("SongSelect"));
}

#[test]
fn clear_cancels_transition_and_same_slide_can_be_presented_again() {
    let (_scratch, mut app, _) = app_with_show();
    app.assign_output_source(0, app.selected);
    app.goto_slide(1);
    assert!(app.outputs[0].transition.is_some());
    app.outputs[0].clear(ClearLayer::All);
    assert!(app.outputs[0].transition.is_none());
    assert!(app.outputs[0].text.is_empty());
    assert_eq!(app.outputs[0].slide_index, None);
    app.goto_slide(1);
    assert_eq!(app.outputs[0].text, "Second slide");
    assert_eq!(app.outputs[0].slide_index, Some(1));
}

#[test]
fn editor_save_survives_navigation_and_restart_and_keeps_unknown_fields() {
    let (scratch, mut app, _) = app_with_show();
    let mut items = app.editbox.as_ref().unwrap().items().to_vec();
    items[0]
        .extra
        .insert("futureProperty".into(), serde_json::json!({"keep": true}));
    items[0].lines.as_mut().unwrap()[0].text[0].value = "Saved worship text".into();
    app.editbox = Some(EditboxCanvas::from_items(&items));
    app.editor_dirty = true;
    app.goto_slide(1);
    assert!(!app.editor_dirty);
    assert!(app.editor_error.is_none());
    let restarted = CanticleApp::with_config(Some(&scratch.0), false);
    assert_eq!(
        restarted.editbox.as_ref().unwrap().items(),
        items.as_slice()
    );
}

#[test]
fn failed_save_sets_edits_aside_instead_of_blocking_navigation() {
    let (scratch, mut app, _) = app_with_show();
    let name = app.listings[app.selected.unwrap()].name.clone();
    std::fs::write(
        scratch.paths().shows_dir().join(format!("{name}.show")),
        "broken JSON",
    )
    .unwrap();
    app.editor_dirty = true;
    app.goto_slide(1);
    assert!(
        !app.editor_dirty,
        "navigation is never held by a failed save"
    );
    let error = app.editor_error.as_ref().unwrap();
    assert!(
        error.contains("Could not save") && error.contains("proworship-unsaved-edits"),
        "{error}"
    );
    assert!(scratch
        .paths()
        .config_dir
        .join("proworship-unsaved-edits")
        .read_dir()
        .unwrap()
        .next()
        .is_some());
    assert!(
        app.editbox.is_none() && !app.edit_mode,
        "set-aside edits are not shown as saved"
    );
}

/// Make a show save fail and the recovery folder unwritable (a file sits where the
/// folder goes), then check the edits are held, retried and block quitting.
#[test]
fn pending_recovery_holds_edits_and_blocks_quit_until_written() {
    let (scratch, mut app, _) = app_with_show();
    let name = app.listings[app.selected.unwrap()].name.clone();
    std::fs::write(
        scratch.paths().shows_dir().join(format!("{name}.show")),
        "broken JSON",
    )
    .unwrap();
    let blocker = scratch.paths().config_dir.join("proworship-unsaved-edits");
    std::fs::write(&blocker, "a file, not a folder").unwrap();
    let mut items = app.editbox.as_ref().unwrap().items().to_vec();
    items[0].lines.as_mut().unwrap()[0].text[0].value = "Unsaved lyric".into();
    app.editbox = Some(EditboxCanvas::from_items(&items));
    app.editor_dirty = true;

    // Quitting is refused and says why; the edits are held in memory.
    assert!(!app.flush_editor_or_set_aside(true));
    assert_eq!(app.pending_recovery.len(), 1);
    let error = app.editor_error.clone().unwrap();
    assert!(error.contains("will not close"), "{error}");
    assert!(!app.retry_pending_recovery(true), "still cannot be written");
    assert_eq!(app.pending_recovery.len(), 1);

    // Once the folder can be made, the held copy is written and quitting is allowed.
    std::fs::remove_file(&blocker).unwrap();
    assert!(app.retry_pending_recovery(true));
    assert!(app.pending_recovery.is_empty());
    let files: Vec<_> = blocker
        .read_dir()
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(files.len(), 1);
    assert!(std::fs::read_to_string(&files[0])
        .unwrap()
        .contains("Unsaved lyric"));
}

#[test]
fn pending_recovery_never_queues_a_record_that_cannot_be_written() {
    let (scratch, mut app, _) = app_with_show();
    let name = app.listings[app.selected.unwrap()].name.clone();
    std::fs::write(
        scratch.paths().shows_dir().join(format!("{name}.show")),
        "broken JSON",
    )
    .unwrap();
    // The editor is gone, so no copy of the edits can be made at all.
    app.editbox = None;
    app.editor_dirty = true;

    // Navigating on is allowed and says so; nothing unwritable is held to block quitting.
    assert!(app.flush_editor_or_set_aside(false));
    assert!(app.pending_recovery.is_empty());
    assert!(
        app.editor_error
            .as_deref()
            .is_some_and(|e| e.contains("could not be kept")),
        "{:?}",
        app.editor_error
    );

    // Closing explains the refusal instead of silently staying open.
    app.editor_dirty = true;
    assert!(!app.flush_editor_or_set_aside(true));
    assert!(
        app.editor_error
            .as_deref()
            .is_some_and(|e| e.contains("will not close")),
        "{:?}",
        app.editor_error
    );
}

#[test]
fn clearing_decorative_layers_preserves_live_position_and_edit_updates() {
    let (_scratch, mut app, _) = app_with_show();
    app.assign_output_source(0, app.selected);
    app.goto_slide(1);
    app.outputs[0].clear(ClearLayer::Effect);
    assert_eq!(app.outputs[0].slide_index, Some(1));
    assert!(app.outputs[0].needs_restore);
    let mut items = app.editbox.as_ref().unwrap().items().to_vec();
    items[0].lines.as_mut().unwrap()[0].text[0].value = "Corrected live text".into();
    app.editbox = Some(EditboxCanvas::from_items(&items));
    app.editor_dirty = true;
    assert!(app.flush_editor());
    assert_eq!(app.outputs[0].text, "Corrected live text");
    app.goto_slide(1);
    assert!(!app.outputs[0].needs_restore);
}

#[test]
fn reselecting_live_show_keeps_position_instead_of_resetting_to_first_slide() {
    let (scratch, mut app, id) = app_with_show();
    app.assign_output_source(0, app.selected);
    app.goto_slide(1);
    let index = app.selected.unwrap();
    app.select(index);
    assert_eq!(app.current_cursor.as_ref().unwrap().index, 1);
    let (other_id, _) = library_actions::create_show(&scratch.paths(), "Other show").unwrap();
    app.refresh_listings().unwrap();
    app.select(app.listing_index_for_show_id(&other_id).unwrap());
    app.select(app.listing_index_for_show_id(&id).unwrap());
    assert_eq!(app.current_cursor.as_ref().unwrap().index, 1);
    app.move_slide(-1);
    assert_eq!(app.outputs[0].slide_index, Some(0));
}

#[test]
fn continuous_plan_moves_outputs_across_items_and_skips_headers_and_placeholders() {
    // Plan: [Worship header] Worship(2 slides) [placeholder] Second(1 slide) [Sermon header]
    let (scratch, mut app, worship) = app_with_show();
    let paths = scratch.paths();
    let (second, _) = library_actions::create_show(&paths, "Second").unwrap();
    let plan = library_actions::create_plan(&paths, "Sunday").unwrap();
    library_actions::add_plan_entry(
        &paths,
        &plan,
        library_actions::NewPlanEntry::Header("Worship"),
        None,
    )
    .unwrap();
    library_actions::add_show_to_plan(&paths, &plan, &worship).unwrap();
    library_actions::add_plan_entry(
        &paths,
        &plan,
        library_actions::NewPlanEntry::Placeholder("Not linked"),
        None,
    )
    .unwrap();
    library_actions::add_show_to_plan(&paths, &plan, &second).unwrap();
    library_actions::add_plan_entry(
        &paths,
        &plan,
        library_actions::NewPlanEntry::Header("Sermon"),
        None,
    )
    .unwrap();
    app.refresh_listings().unwrap();
    app.projects = Some(canticle_store::load_projects(&paths).unwrap());
    app.library_tab = LibraryTab::Plans;
    app.selected_plan = Some(plan.clone());
    assert_eq!(app.continuous_plan_id().as_deref(), Some(plan.as_str()));

    // The operator had the output on the Worship show; presenting the plan starts there.
    let worship_index = app.listing_index_for_show_id(&worship).unwrap();
    let second_index = app.listing_index_for_show_id(&second).unwrap();
    app.select(worship_index);
    app.assign_output_source(0, Some(worship_index));
    app.present_plan_slide(1, worship_index, 1);
    assert_eq!(app.outputs[0].slide_index, Some(1));
    assert_eq!(app.outputs[0].text, "Second slide");

    // Next at Worship's last slide skips the placeholder and lands on Second's first slide.
    app.move_slide(1);
    assert_eq!(
        app.outputs[0].source.as_deref(),
        Some(second.as_str()),
        "output followed the plan"
    );
    assert_eq!(app.outputs[0].slide_index, Some(0));
    assert_eq!(app.outputs[0].text, "Add your text");
    assert_eq!(app.selected, Some(second_index));
    assert_eq!(app.plan_live_entry, Some((plan.clone(), 3)));
    assert!(
        app.outputs[0].transition.is_some(),
        "crossing items uses the normal transition"
    );

    // Next at the end of the plan (only a header follows) stays put.
    app.move_slide(1);
    assert_eq!(
        (app.outputs[0].source.as_deref(), app.outputs[0].slide_index),
        (Some(second.as_str()), Some(0))
    );

    // Previous goes back to Worship's last slide.
    app.move_slide(-1);
    assert_eq!(app.outputs[0].source.as_deref(), Some(worship.as_str()));
    assert_eq!(app.outputs[0].slide_index, Some(1));

    // Turning continuous mode off restores plain single-show navigation.
    app.continuous_plan = false;
    app.move_slide(1);
    assert_eq!(app.outputs[0].source.as_deref(), Some(worship.as_str()));
}

#[test]
fn plan_items_use_their_arrangement_skip_hidden_items_and_report_now_next() {
    // Plan: [Worship header] Worship (arrangement "Short": 1 slide) | Second (hidden) | [Sermon header] Third
    let (scratch, mut app, worship) = app_with_show();
    let paths = scratch.paths();
    let worship_name = app.listings[app.listing_index_for_show_id(&worship).unwrap()]
        .name
        .clone();
    let (_, mut show) = canticle_store::load_show(&paths.shows_dir(), &worship_name).unwrap();
    let mut short = show.layouts.values().next().unwrap().clone();
    short.name = "Short".into();
    short.slides.truncate(1);
    show.layouts.insert("short".into(), short);
    canticle_store::save_show(&paths.shows_dir(), &worship, &worship_name, &show).unwrap();
    let (second, _) = library_actions::create_show(&paths, "Second").unwrap();
    let (third, _) = library_actions::create_show(&paths, "Third").unwrap();
    let plan = library_actions::create_plan(&paths, "Sunday").unwrap();
    library_actions::add_plan_entry(
        &paths,
        &plan,
        library_actions::NewPlanEntry::Header("Worship"),
        None,
    )
    .unwrap();
    library_actions::add_show_to_plan(&paths, &plan, &worship).unwrap();
    library_actions::add_show_to_plan(&paths, &plan, &second).unwrap();
    library_actions::add_plan_entry(
        &paths,
        &plan,
        library_actions::NewPlanEntry::Header("Sermon"),
        None,
    )
    .unwrap();
    library_actions::add_show_to_plan(&paths, &plan, &third).unwrap();
    library_actions::set_plan_item_layout(&paths, &plan, 1, Some("short")).unwrap();
    library_actions::set_plan_item_hidden(&paths, &plan, 2, true).unwrap();
    app.refresh_listings().unwrap();
    app.projects = Some(canticle_store::load_projects(&paths).unwrap());
    app.library_tab = LibraryTab::Plans;
    app.selected_plan = Some(plan.clone());

    assert_eq!(
        app.plan_stage_text(),
        (None, None, None),
        "nothing presented yet"
    );
    let worship_index = app.listing_index_for_show_id(&worship).unwrap();
    app.select(worship_index);
    app.assign_output_source(0, Some(worship_index));
    app.present_plan_slide(1, worship_index, 0);
    let active = canticle_store::load_show(&paths.shows_dir(), &worship_name)
        .unwrap()
        .1
        .settings
        .active_layout;
    assert_eq!(
        active, "short",
        "presenting the item switched the show to its arrangement"
    );
    assert_eq!(app.current_cursor.as_ref().unwrap().layout_id, "short");
    assert_eq!(
        app.plan_stage_text(),
        (
            Some(format!("Worship › {worship_name}")),
            Some("Third".into()),
            Some("Sermon".into())
        ),
        "hidden Second is not next"
    );

    // "Short" has one slide, so next leaves Worship and skips the hidden item.
    app.move_slide(1);
    assert_eq!(app.outputs[0].source.as_deref(), Some(third.as_str()));
    assert_eq!(app.plan_live_entry, Some((plan.clone(), 4)));
    assert_eq!(
        app.plan_stage_text(),
        (Some("Sermon › Third".into()), None, None)
    );
}

#[test]
fn stage_display_follows_the_live_output_and_shows_next_slide_then_next_item() {
    let (scratch, mut app, worship) = app_with_show();
    let paths = scratch.paths();
    let (second, _) = library_actions::create_show(&paths, "Second").unwrap();
    let plan = library_actions::create_plan(&paths, "Sunday").unwrap();
    library_actions::add_show_to_plan(&paths, &plan, &worship).unwrap();
    library_actions::add_show_to_plan(&paths, &plan, &second).unwrap();
    app.refresh_listings().unwrap();
    app.projects = Some(canticle_store::load_projects(&paths).unwrap());
    app.library_tab = LibraryTab::Plans;
    app.selected_plan = Some(plan.clone());
    let worship_index = app.listing_index_for_show_id(&worship).unwrap();
    app.select(worship_index);
    app.assign_output_source(0, Some(worship_index));

    app.present_plan_slide(0, worship_index, 0);
    let snap = app.stage_snapshot();
    assert_eq!(snap.counter.as_deref(), Some("1 / 2"));
    assert_eq!(snap.next.as_deref(), Some("Second slide"));
    assert_eq!(snap.plan_next.as_deref(), Some("Second"));

    // Last slide of the item: "next" previews the next plan item's first slide.
    app.present_plan_slide(0, worship_index, 1);
    let snap = app.stage_snapshot();
    assert_eq!(snap.current, "Second slide");
    assert_eq!(snap.counter.as_deref(), Some("2 / 2"));
    assert_eq!(snap.next.as_deref(), Some("Add your text"));
    assert_eq!(snap.plan_next.as_deref(), Some("Second"));
}

#[test]
fn a_new_song_uses_the_general_line_limit_when_saved() {
    let scratch = Scratch::new();
    let paths = scratch.paths();
    library_actions::initialize(&paths).unwrap();
    let mut settings = canticle_store::load_settings(&paths.config_dir).unwrap();
    settings.default_lines_per_slide = 3;
    canticle_store::save_settings(&paths.config_dir, &settings).unwrap();
    let mut app = CanticleApp::with_config(Some(&scratch.0), false);
    app.item_draft.name = "Song layout test".into();
    app.new_entry_lyrics = "Line one\nLine two\nLine three\nLine four\n\nNext verse".into();
    app.create_library_entry();

    let (_, song) = canticle_store::load_show(&paths.shows_dir(), "Song layout test").unwrap();
    let cursor = canticle_model::LayoutCursor::new(&song).unwrap();
    let slides = cursor.resolve_all(&song);
    assert_eq!(
        slides
            .iter()
            .map(|r| r.slide.items[0].lines.as_ref().unwrap().len())
            .collect::<Vec<_>>(),
        &[3, 1, 1]
    );
    assert_eq!(slides[2].slide.group.as_deref(), Some("Verse 2"));
}

#[test]
fn timed_slides_follow_live_output_and_only_cross_a_continuous_plan() {
    use std::time::{Duration, Instant};

    let (scratch, mut app, worship) = app_with_show();
    let paths = scratch.paths();
    let (reading, reading_name) =
        library_actions::create_show(&paths, "Scripture Reading").unwrap();
    let plan = library_actions::create_plan(&paths, "Sunday").unwrap();
    library_actions::add_show_to_plan(&paths, &plan, &worship).unwrap();
    library_actions::add_show_to_plan(&paths, &plan, &reading).unwrap();
    let (id, mut show) = canticle_store::load_show(&paths.shows_dir(), "Worship").unwrap();
    let layout = show.settings.active_layout.clone();
    for entry in &mut show.layouts.get_mut(&layout).unwrap().slides {
        entry.next_timer = Some(2.0);
    }
    show.meta.key = Some("D".into());
    canticle_store::save_show(&paths.shows_dir(), &id, "Worship", &show).unwrap();
    let (_, mut next) = canticle_store::load_show(&paths.shows_dir(), &reading_name).unwrap();
    next.meta.key = Some("G".into());
    canticle_store::save_show(&paths.shows_dir(), &reading, &reading_name, &next).unwrap();

    app.refresh_listings().unwrap();
    app.projects = Some(canticle_store::load_projects(&paths).unwrap());
    app.library_tab = LibraryTab::Plans;
    app.selected_plan = Some(plan.clone());
    let index = app.listing_index_for_show_id(&worship).unwrap();
    app.select(index);
    app.assign_output_source(0, Some(index));
    app.present_plan_slide(0, index, 0);

    let ctx = egui::Context::default();
    let now = Instant::now();
    assert_eq!(app.stage_snapshot().next_key.as_deref(), Some("D"));
    app.tick_slide_timers(&ctx, now);
    app.tick_slide_timers(&ctx, now + Duration::from_millis(1999));
    assert_eq!(app.outputs[0].slide_index, Some(0));
    app.tick_slide_timers(&ctx, now + Duration::from_secs(2));
    assert_eq!(app.outputs[0].slide_index, Some(1));
    assert_eq!(app.stage_snapshot().next_key.as_deref(), Some("G"));

    app.continuous_plan = false;
    app.tick_slide_timers(&ctx, now + Duration::from_secs(2));
    app.tick_slide_timers(&ctx, now + Duration::from_secs(4));
    assert_eq!(app.outputs[0].source.as_deref(), Some(worship.as_str()));

    app.continuous_plan = true;
    app.goto_slide(0);
    app.tick_slide_timers(&ctx, now + Duration::from_secs(5));
    app.goto_slide(1);
    app.tick_slide_timers(&ctx, now + Duration::from_secs(5));
    app.tick_slide_timers(&ctx, now + Duration::from_secs(7));
    assert_eq!(app.outputs[0].source.as_deref(), Some(reading.as_str()));
    assert_eq!(app.plan_live_entry, Some((plan, 1)));
}

#[test]
fn audience_and_stage_messages_have_independent_surface_state() {
    let (_scratch, mut app, _) = app_with_show();
    app.stage.message = "Stand by".into();
    app.stage.show_message(true);
    app.show_audience_message(0);
    let audience = app.outputs[0].message_text_items[0].text.clone();
    assert_ne!(audience, "Stand by");
    assert_eq!(app.rp.data.recent_messages[0].text, audience);
    assert_eq!(app.stage_snapshot().message.as_deref(), Some("Stand by"));

    app.clear_messages();
    assert!(app.outputs[0].message_text_items.is_empty());
    assert!(app.stage_snapshot().message.is_none());
    assert_eq!(app.rp.data.recent_messages.len(), 1);
}

#[test]
fn audience_light_turns_off_only_on_the_confirming_press() {
    use std::time::{Duration, Instant};
    let (_scratch, mut app, _id) = app_with_show();
    assert!(!app.outputs.is_empty());
    let t0 = Instant::now();
    app.audience_light_press(t0);
    assert!(!app.outputs.is_empty(), "first click only arms");
    assert!(app.audience_arm.is_armed(t0));
    // The second click of a double-click is ignored.
    app.audience_light_press(t0 + Duration::from_millis(120));
    assert!(!app.outputs.is_empty(), "a double-click does not confirm");
    app.audience_light_press(t0 + Duration::from_millis(900));
    assert!(
        app.outputs.is_empty(),
        "a later second click turns the screens off"
    );
    assert!(app.audience_turned_off);
    // Turning on from the light is immediate.
    app.audience_light_press(t0 + Duration::from_secs(2));
    assert!(!app.outputs.is_empty());
}

#[test]
fn menu_shortcut_and_midi_turn_the_audience_off_at_once() {
    // Native menu (Screens > Audience), Cmd+3 and MIDI toggle_audience all go through
    // `toggle_audience`, which never asks for a confirming press.
    let (_scratch, mut app, _id) = app_with_show();
    app.toggle_audience();
    assert!(app.outputs.is_empty(), "one press turns the screens off");
    assert!(app.audience_turned_off);
    app.toggle_audience();
    assert!(!app.outputs.is_empty(), "and one press turns them on");
    // The light's arm is not shared: arming from the light, then a menu press, turns
    // off at once and leaves nothing armed for the light.
    let t0 = std::time::Instant::now();
    app.audience_light_press(t0);
    assert!(app.audience_arm.is_armed(t0));
    app.run_menu_command(
        &egui::Context::default(),
        menu_bar::MenuCommand::ToggleAudience,
    );
    assert!(app.outputs.is_empty());
    assert!(!app.audience_arm.is_armed(t0));
}

#[test]
fn clear_all_empties_the_screens_but_keeps_them_open() {
    let (_scratch, mut app, _id) = app_with_show();
    app.goto_slide(1);
    app.assign_output_source(0, app.selected);
    assert_eq!(app.outputs[0].slide_index, Some(1));
    app.outputs[0].native_lyrics_blocks = vec!["One".into(), "Two".into()];
    app.outputs[0].native_lyrics_index = Some(1);
    app.clear_everything();
    assert_eq!(app.outputs.len(), 1, "Clear All never closes a screen");
    assert_eq!(app.outputs[0].slide_index, None);
    assert!(app.outputs[0].native_lyrics_blocks.is_empty());
    assert_eq!(app.outputs[0].native_lyrics_index, None);
    assert!(app.rp.audience_message().is_none());
}

#[test]
fn clear_all_drops_a_pending_scripture_suggestion() {
    let (_scratch, mut app, _id) = app_with_show();
    app.smart.pending = Some(smart::PendingScripture {
        scripture: canticle_ai::scripture::ScriptureMatch {
            reference: "John 3:16".into(),
            book_id: "JHN".into(),
            chapter: 3,
            verse_start: 16,
            verse_end: 16,
            confidence: 99,
            kind: canticle_ai::scripture::MatchKind::Reference,
        },
        preview: "For God so loved the world".into(),
        at: std::time::Instant::now(),
    });
    app.clear_everything();
    assert!(app.smart.pending.is_none());
}

#[test]
fn next_marker_in_the_following_item_skips_disabled_slides_like_next_does() {
    // Plan: Worship (2 slides), Third (2 slides, the first disabled).
    let (scratch, mut app, worship) = app_with_show();
    let paths = scratch.paths();
    let (third, third_name) = library_actions::create_show(&paths, "Third").unwrap();
    let (_, mut show) = canticle_store::load_show(&paths.shows_dir(), &third_name).unwrap();
    let cursor = canticle_model::LayoutCursor::new(&show).unwrap();
    let first = cursor.layout(&show).unwrap().slides[0].clone();
    show.slides
        .insert("third-second".into(), show.slides[&first.id].clone());
    let mut reference = first;
    reference.id = "third-second".into();
    let layout = show.layouts.get_mut(&cursor.layout_id).unwrap();
    layout.slides[0].disabled = Some(true);
    layout.slides.push(reference);
    canticle_store::save_show(&paths.shows_dir(), &third, &third_name, &show).unwrap();
    let plan = library_actions::create_plan(&paths, "Sunday").unwrap();
    library_actions::add_show_to_plan(&paths, &plan, &worship).unwrap();
    library_actions::add_show_to_plan(&paths, &plan, &third).unwrap();
    app.refresh_listings().unwrap();
    app.projects = Some(canticle_store::load_projects(&paths).unwrap());
    app.library_tab = LibraryTab::Plans;
    app.selected_plan = Some(plan.clone());
    let worship_index = app.listing_index_for_show_id(&worship).unwrap();
    let third_index = app.listing_index_for_show_id(&third).unwrap();
    app.select(worship_index);
    app.assign_output_source(0, Some(worship_index));

    app.present_plan_slide(0, worship_index, 0);
    assert_eq!(
        app.plan_boundary_target(1),
        None,
        "inside the item: NEXT is the next card here"
    );
    app.present_plan_slide(0, worship_index, 1);
    assert_eq!(
        app.plan_boundary_target(1),
        Some(Some((1, third_index, 1))),
        "NEXT skips Third's disabled first slide"
    );
    // And Next really lands there.
    app.move_slide(1);
    assert_eq!(app.selected, Some(third_index));
    assert_eq!(app.current_cursor.as_ref().unwrap().index, 1);
    // At the end of the plan there is nothing to mark.
    assert_eq!(app.plan_boundary_target(1), Some(None));
}

#[test]
fn next_preview_matches_the_slide_next_puts_live() {
    let (_scratch, mut app, _) = app_with_show();
    app.goto_slide(0);
    app.assign_output_source(0, app.selected);
    let target = app.next_present_target().expect("second slide is next");
    assert_eq!(target.position, 1);
    match app.next_preview() {
        crate::next_slide::NextPreview::Slide { caption, snapshot } => {
            assert_eq!(caption, "Second slide");
            assert_eq!(snapshot.text, "Second slide");
        }
        other => panic!("expected a next-slide preview, got {other:?}"),
    }
    app.move_slide(1);
    assert_eq!(app.outputs[0].text, "Second slide");
    assert_eq!(app.current_cursor.as_ref().unwrap().index, 1);
    assert!(app.next_present_target().is_none());
    assert!(matches!(
        app.next_preview(),
        crate::next_slide::NextPreview::End
    ));
}

#[test]
fn next_preview_and_service_order_follow_the_next_plan_item() {
    let (scratch, mut app, worship) = app_with_show();
    let paths = scratch.paths();
    let (second, _) = library_actions::create_show(&paths, "Amazing Grace").unwrap();
    let plan = library_actions::create_plan(&paths, "Sunday").unwrap();
    library_actions::add_show_to_plan(&paths, &plan, &worship).unwrap();
    library_actions::add_show_to_plan(&paths, &plan, &second).unwrap();
    app.refresh_listings().unwrap();
    app.projects = Some(canticle_store::load_projects(&paths).unwrap());
    app.library_tab = LibraryTab::Plans;
    app.selected_plan = Some(plan.clone());
    app.continuous_plan = true;
    let worship_index = app.listing_index_for_show_id(&worship).unwrap();
    let second_index = app.listing_index_for_show_id(&second).unwrap();
    app.select(worship_index);
    app.assign_output_source(0, Some(worship_index));
    app.present_plan_slide(0, worship_index, 1);

    let target = app.next_present_target().expect("next plan item");
    assert_eq!(target.show_index, second_index);
    assert_eq!(target.plan_entry, Some(1));
    assert_eq!(app.next_plan_entry(), Some(1));
    match app.next_preview() {
        crate::next_slide::NextPreview::Slide { caption, .. } => {
            assert!(!caption.trim().is_empty(), "{caption}");
        }
        other => panic!("expected the next item preview, got {other:?}"),
    }
    let preview_text = app.outputs[0].text.clone();
    app.move_slide(1);
    assert_eq!(app.selected, Some(second_index));
    assert_ne!(app.outputs[0].text, preview_text);
    assert_eq!(app.plan_live_entry, Some((plan, 1)));
}

#[test]
fn next_preview_keeps_a_video_background_on_the_thumbnail_path() {
    let (scratch, mut app, id) = app_with_show();
    let paths = scratch.paths();
    let name = app.listings[app.selected.unwrap()].name.clone();
    let (_, mut show) = canticle_store::load_show(&paths.shows_dir(), &name).unwrap();
    show.media.insert(
        "loop".into(),
        serde_json::from_value(serde_json::json!({
            "name": "loop",
            "path": "/tmp/public-domain-loop.mp4"
        }))
        .unwrap(),
    );
    let layout = show.settings.active_layout.clone();
    show.layouts.get_mut(&layout).unwrap().slides[1].background = Some("loop".into());
    canticle_store::save_show(&paths.shows_dir(), &id, &name, &show).unwrap();
    app.select(app.selected.unwrap());
    app.goto_slide(0);
    match app.next_preview() {
        crate::next_slide::NextPreview::Slide { snapshot, .. } => {
            assert_eq!(
                snapshot.background_path.as_deref(),
                Some("/tmp/public-domain-loop.mp4")
            );
        }
        other => panic!("expected a video next slide, got {other:?}"),
    }
}

#[test]
fn next_preview_uses_the_target_plan_entry_arrangement() {
    // Same song twice: first the full arrangement, then "Short" with different text.
    let (scratch, mut app, worship) = app_with_show();
    let paths = scratch.paths();
    let worship_name = app.listings[app.listing_index_for_show_id(&worship).unwrap()]
        .name
        .clone();
    let (_, mut show) = canticle_store::load_show(&paths.shows_dir(), &worship_name).unwrap();
    let mut short = show.layouts.values().next().unwrap().clone();
    short.name = "Short".into();
    short.slides.truncate(1);
    let mut short_slide = show.slides[&short.slides[0].id].clone();
    short_slide.items[0].lines.as_mut().unwrap()[0].text[0].value = "Short arrangement".into();
    show.slides.insert("short-slide".into(), short_slide);
    short.slides[0].id = "short-slide".into();
    show.layouts.insert("short".into(), short);
    canticle_store::save_show(&paths.shows_dir(), &worship, &worship_name, &show).unwrap();
    let plan = library_actions::create_plan(&paths, "Sunday").unwrap();
    library_actions::add_show_to_plan(&paths, &plan, &worship).unwrap();
    library_actions::add_show_to_plan(&paths, &plan, &worship).unwrap();
    library_actions::set_plan_item_layout(&paths, &plan, 1, Some("short")).unwrap();
    app.refresh_listings().unwrap();
    app.projects = Some(canticle_store::load_projects(&paths).unwrap());
    app.library_tab = LibraryTab::Plans;
    app.selected_plan = Some(plan);
    app.continuous_plan = true;
    let worship_index = app.listing_index_for_show_id(&worship).unwrap();
    app.select(worship_index);
    app.assign_output_source(0, Some(worship_index));
    app.present_plan_slide(0, worship_index, 1);

    let target = app.next_present_target().expect("second plan entry");
    assert_eq!(target.plan_entry, Some(1));
    assert_eq!(target.layout_id, "short");
    match app.next_preview() {
        crate::next_slide::NextPreview::Slide { caption, snapshot } => {
            assert_eq!(caption, "Short arrangement");
            assert_eq!(snapshot.text, "Short arrangement");
        }
        other => panic!("expected the short arrangement preview, got {other:?}"),
    }
    assert_eq!(
        app.stage_snapshot().next.as_deref(),
        Some("Short arrangement")
    );
    app.move_slide(1);
    assert_eq!(app.outputs[0].text, "Short arrangement");
}

#[test]
fn browsing_another_song_keeps_the_live_next_and_says_advance_will_not_change_the_screen() {
    let (scratch, mut app, worship) = app_with_show();
    let paths = scratch.paths();
    let (other, _) = library_actions::create_show(&paths, "Amazing Grace").unwrap();
    app.refresh_listings().unwrap();
    let worship_index = app.listing_index_for_show_id(&worship).unwrap();
    let other_index = app.listing_index_for_show_id(&other).unwrap();
    app.select(worship_index);
    app.assign_output_source(0, Some(worship_index));
    app.goto_slide(0);
    let live_before = app.outputs[0].text.clone();

    app.select(other_index);
    let context = app.preview_context().expect("live output");
    assert_eq!(context.current, live_before);
    assert_eq!(context.next.as_deref(), Some("Second slide"));
    assert!(matches!(
        app.next_preview(),
        crate::next_slide::NextPreview::Hidden("→ won't change the screen")
    ));
    app.move_slide(1);
    assert_eq!(app.outputs[0].text, live_before);
    assert_eq!(app.outputs[0].source.as_deref(), Some(worship.as_str()));
}

#[test]
fn live_plan_mark_falls_back_when_the_stored_entry_is_stale() {
    let (scratch, mut app, worship) = app_with_show();
    let paths = scratch.paths();
    let (second, _) = library_actions::create_show(&paths, "Second").unwrap();
    let plan = library_actions::create_plan(&paths, "Sunday").unwrap();
    library_actions::add_show_to_plan(&paths, &plan, &worship).unwrap();
    library_actions::add_show_to_plan(&paths, &plan, &second).unwrap();
    app.refresh_listings().unwrap();
    app.projects = Some(canticle_store::load_projects(&paths).unwrap());
    app.library_tab = LibraryTab::Plans;
    app.selected_plan = Some(plan.clone());
    let worship_index = app.listing_index_for_show_id(&worship).unwrap();
    let second_index = app.listing_index_for_show_id(&second).unwrap();
    app.select(worship_index);
    app.assign_output_source(0, Some(worship_index));
    app.present_plan_slide(0, worship_index, 0);
    assert_eq!(app.validated_live_plan_entry(&plan), Some(0));

    // Presenting a library song leaves the stored plan entry behind.
    app.select(second_index);
    app.assign_output_source(0, Some(second_index));
    app.goto_slide(0);
    app.plan_live_show = Some(second.clone());
    assert_eq!(app.plan_live_entry, Some((plan.clone(), 0)));
    assert_eq!(app.validated_live_plan_entry(&plan), Some(1));

    // Reordering so the stored index no longer holds the live show.
    app.plan_live_show = Some(worship.clone());
    app.plan_live_entry = Some((plan.clone(), 1));
    assert_eq!(app.validated_live_plan_entry(&plan), Some(0));
}

#[test]
fn stage_still_names_the_next_plan_item_when_continuous_is_off() {
    let (scratch, mut app, worship) = app_with_show();
    let paths = scratch.paths();
    let (second, _) = library_actions::create_show(&paths, "Second").unwrap();
    let plan = library_actions::create_plan(&paths, "Sunday").unwrap();
    library_actions::add_show_to_plan(&paths, &plan, &worship).unwrap();
    library_actions::add_show_to_plan(&paths, &plan, &second).unwrap();
    app.refresh_listings().unwrap();
    app.projects = Some(canticle_store::load_projects(&paths).unwrap());
    app.library_tab = LibraryTab::Plans;
    app.selected_plan = Some(plan);
    app.continuous_plan = true;
    let worship_index = app.listing_index_for_show_id(&worship).unwrap();
    app.select(worship_index);
    app.assign_output_source(0, Some(worship_index));
    app.present_plan_slide(0, worship_index, 1);
    app.continuous_plan = false;
    assert!(app.next_present_target().is_none());
    assert_eq!(app.stage_snapshot().next.as_deref(), Some("Add your text"));
}

#[test]
fn stage_keeps_a_blank_next_slide_instead_of_the_following_song() {
    let (scratch, mut app, worship) = app_with_show();
    let paths = scratch.paths();
    let name = app.listings[app.listing_index_for_show_id(&worship).unwrap()]
        .name
        .clone();
    let (_, mut show) = canticle_store::load_show(&paths.shows_dir(), &name).unwrap();
    show.slides.get_mut("second").unwrap().items[0]
        .lines
        .as_mut()
        .unwrap()[0]
        .text[0]
        .value
        .clear();
    canticle_store::save_show(&paths.shows_dir(), &worship, &name, &show).unwrap();
    let (second, _) = library_actions::create_show(&paths, "Amazing Grace").unwrap();
    let plan = library_actions::create_plan(&paths, "Sunday").unwrap();
    library_actions::add_show_to_plan(&paths, &plan, &worship).unwrap();
    library_actions::add_show_to_plan(&paths, &plan, &second).unwrap();
    app.refresh_listings().unwrap();
    app.projects = Some(canticle_store::load_projects(&paths).unwrap());
    app.library_tab = LibraryTab::Plans;
    app.selected_plan = Some(plan);
    app.continuous_plan = true;
    let worship_index = app.listing_index_for_show_id(&worship).unwrap();
    app.select(worship_index);
    app.assign_output_source(0, Some(worship_index));
    app.present_plan_slide(0, worship_index, 0);

    let target = app
        .next_present_target()
        .expect("blank slide is still next");
    assert_eq!(target.position, 1);
    assert_eq!(target.show_index, worship_index);
    assert_eq!(app.stage_snapshot().next.as_deref(), Some(""));
    assert_eq!(
        app.preview_context().unwrap().next.as_deref(),
        Some(""),
        "the context card must not jump to the next song"
    );
    app.move_slide(1);
    assert_eq!(app.outputs[0].source.as_deref(), Some(worship.as_str()));
    assert_eq!(app.outputs[0].slide_index, Some(1));
    assert!(app.outputs[0].text.trim().is_empty());
}

/// Switching to Presenter with slide edits that cannot be saved sets them aside once
/// (like moving to another slide) and leaves the editor, so the live bar and arrow keys
/// work; later Presenter frames do not retry the save.
#[test]
fn presenter_switch_sets_unsaveable_slide_edits_aside_once() {
    let (scratch, mut app, _) = app_with_show();
    let name = app.listings[app.selected.unwrap()].name.clone();
    let show_file = scratch.paths().shows_dir().join(format!("{name}.show"));
    let saved = std::fs::read(&show_file).unwrap();
    std::fs::write(&show_file, "broken JSON").unwrap();
    app.edit_mode = true;
    app.editor_dirty = true;
    app.set_app_mode(AppMode::Presenter);
    assert!(!app.edit_mode, "Presenter is not held in the slide editor");
    assert!(!app.editor_dirty);
    let error = app.editor_error.clone().unwrap();
    assert!(error.contains("proworship-unsaved-edits"), "{error}");
    let recovery = scratch.paths().config_dir.join("proworship-unsaved-edits");
    let count = || recovery.read_dir().unwrap().count();
    assert_eq!(count(), 1);
    for _ in 0..3 {
        app.enforce_app_mode();
    }
    assert_eq!(count(), 1, "no per-frame retries");
    assert!(!app.edit_mode);
    // Arrow keys move the slide again (once the show can be read).
    std::fs::write(&show_file, saved).unwrap();
    app.move_slide(1);
    assert_eq!(app.current_cursor.as_ref().map(|c| c.index), Some(1));
}

#[test]
fn preview_context_reports_only_what_the_previewed_output_has_live() {
    use right_panel::PreviewStatus;
    let (_scratch, mut app, worship) = app_with_show();
    let index = app.listing_index_for_show_id(&worship).unwrap();
    app.select(index);

    // A selected show is not live: no current/next is made up from it.
    assert_eq!(app.preview_status(), PreviewStatus::NoSlide);
    assert_eq!(app.preview_context(), None);

    app.assign_output_source(0, Some(index));
    assert_eq!(app.preview_status(), PreviewStatus::Live);
    let context = app.preview_context().unwrap();
    assert_eq!(context.current, "Add your text");
    assert_eq!(context.next.as_deref(), Some("Second slide"));
    assert_eq!(context.counter.as_deref(), Some("1 / 2"));
    assert!(!context.hidden_by_look);

    app.outputs[0].look.slide = false;
    assert!(app.preview_context().unwrap().hidden_by_look);

    app.clear_outputs(ClearLayer::Text);
    assert_eq!(app.preview_status(), PreviewStatus::NoSlide);
    assert_eq!(app.preview_context(), None);

    app.outputs.clear();
    assert_eq!(app.preview_status(), PreviewStatus::AudienceOff);
    assert_eq!(app.preview_context(), None);
}

fn live_show() -> (Scratch, CanticleApp, String) {
    let (scratch, mut app, id) = app_with_show();
    app.assign_output_source(0, app.selected);
    (scratch, app, id)
}

/// Public-domain Amazing Grace lines arranged as Title, Verse 1, Chorus, Verse 2, Bridge.
fn app_with_grouped_song() -> (Scratch, CanticleApp, String) {
    grouped_song(&[
        ("Title Slide", None, "Amazing Grace"),
        (
            "Verse 1",
            Some("verse"),
            "Amazing grace, how sweet the sound",
        ),
        ("Chorus", Some("chorus"), "How sweet the sound"),
        (
            "Verse 2",
            Some("verse"),
            "'Twas grace that taught my heart to fear",
        ),
        (
            "Bridge",
            Some("bridge"),
            "Through many dangers, toils and snares",
        ),
    ])
}

fn grouped_song(sections: &[(&str, Option<&str>, &str)]) -> (Scratch, CanticleApp, String) {
    let scratch = Scratch::new();
    let paths = scratch.paths();
    library_actions::initialize(&paths).unwrap();
    let (id, name) = library_actions::create_show(&paths, "Amazing Grace").unwrap();
    let (_, mut show) = canticle_store::load_show(&paths.shows_dir(), &name).unwrap();
    let cursor = canticle_model::LayoutCursor::new(&show).unwrap();
    let template_id = cursor.layout(&show).unwrap().slides[0].id.clone();
    let template = show.slides[&template_id].clone();
    let placement = cursor.layout(&show).unwrap().slides[0].clone();
    show.slides.clear();
    show.layouts
        .get_mut(&cursor.layout_id)
        .unwrap()
        .slides
        .clear();
    for (index, (group, global_group, line)) in sections.iter().enumerate() {
        let slide_id = format!("s{index:04}");
        let mut slide = template.clone();
        slide.group = Some((*group).into());
        slide.global_group = global_group.map(str::to_owned);
        slide.items[0].lines.as_mut().unwrap()[0].text[0].value = (*line).into();
        show.slides.insert(slide_id.clone(), slide);
        let mut entry = placement.clone();
        entry.id = slide_id;
        show.layouts
            .get_mut(&cursor.layout_id)
            .unwrap()
            .slides
            .push(entry);
    }
    canticle_store::save_show(&paths.shows_dir(), &id, &name, &show).unwrap();
    let mut app = CanticleApp::with_config(Some(&scratch.0), false);
    let viewport = egui::ViewportId::from_hash_of("workflow-output");
    app.outputs.push(OutputWindow::blank(viewport));
    app.assign_output_source(0, app.selected);
    (scratch, app, id)
}

fn cursor_index(app: &CanticleApp) -> usize {
    app.current_cursor.as_ref().unwrap().index
}

fn press_key(app: &mut CanticleApp, key: egui::Key, modifiers: egui::Modifiers) {
    let ctx = egui::Context::default();
    ctx.run_ui(
        egui::RawInput {
            events: vec![egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            }],
            ..Default::default()
        },
        |ui| {
            app.handle_show_slide_keys(ui);
            app.handle_show_group_keys(ui);
            let esc_pressed = ui.input(|i| i.key_pressed(show_keys::CLEAR_ALL_KEY));
            let esc_guard = app.esc_state.guard(
                app.edit_mode,
                app.show_settings || app.show_remote || app.show_pco,
                ui.ctx().text_edit_focused(),
                show_keys::overlay_open(ui.ctx()),
            );
            app.handle_show_clear_all(ui, esc_pressed, esc_guard);
        },
    )
    .drop_without_applying_deltas();
}

fn queue_remote(app: &mut CanticleApp, action: canticle_remote_server::RemoteAction) {
    let (handler, rx) = canticle_remote_server::queued_actions(REMOTE_QUEUE_CAPACITY);
    app.remote_action_rx = Some(rx);
    handler(
        canticle_remote_server::RemoteCommand {
            action,
            item_scope: None,
        },
        &Default::default(),
    );
    app.poll_remote_actions();
}

fn run_named_macro(app: &mut CanticleApp, actions: Vec<right_panel::MacroAction>) {
    app.rp.data.macros = vec![right_panel::MacroDef {
        name: "Live".into(),
        actions,
    }];
    app.run_macro(0);
}

/// Characterization: cue, next, previous and clear through the shared command
/// boundary and each listed input. Public-domain fixture text only.
#[test]
fn cue_presents_the_chosen_slide_on_the_assigned_output() {
    let (_scratch, mut app, _) = live_show();
    assert_eq!(cursor_index(&app), 0);
    assert_eq!(app.outputs[0].text, "Add your text");
    app.apply_live_command(live_commands::LiveCommand::Cue(1));
    assert_eq!(cursor_index(&app), 1);
    assert_eq!(app.outputs[0].slide_index, Some(1));
    assert_eq!(app.outputs[0].text, "Second slide");
}

#[test]
fn next_and_previous_move_within_the_show_and_stop_at_the_ends() {
    let (_scratch, mut app, _) = live_show();
    app.apply_live_command(live_commands::LiveCommand::Previous);
    assert_eq!(cursor_index(&app), 0, "previous at the first slide stays");
    app.apply_live_command(live_commands::LiveCommand::Next);
    assert_eq!(cursor_index(&app), 1);
    assert_eq!(app.outputs[0].text, "Second slide");
    app.apply_live_command(live_commands::LiveCommand::Next);
    assert_eq!(cursor_index(&app), 1, "next at the last slide stays");
    app.apply_live_command(live_commands::LiveCommand::Previous);
    assert_eq!(cursor_index(&app), 0);
    assert_eq!(app.outputs[0].text, "Add your text");
}

#[test]
fn clear_slide_takes_the_words_off_and_keeps_the_screens_open() {
    let (_scratch, mut app, _) = live_show();
    app.apply_live_command(live_commands::LiveCommand::Cue(1));
    app.apply_live_command(live_commands::LiveCommand::Clear(ClearLayer::Text));
    assert_eq!(app.outputs.len(), 1);
    assert_eq!(app.outputs[0].slide_index, None);
    assert_eq!(
        cursor_index(&app),
        1,
        "the operator cursor stays on the slide"
    );
}

#[test]
fn keyboard_arrows_and_clicker_page_keys_advance_and_retreat() {
    let (_scratch, mut app, _) = live_show();
    press_key(&mut app, egui::Key::ArrowRight, egui::Modifiers::NONE);
    assert_eq!(cursor_index(&app), 1);
    press_key(&mut app, egui::Key::PageDown, egui::Modifiers::NONE);
    assert_eq!(
        cursor_index(&app),
        1,
        "clicker next at the last slide stays"
    );
    press_key(&mut app, egui::Key::ArrowLeft, egui::Modifiers::NONE);
    assert_eq!(cursor_index(&app), 0);
    press_key(&mut app, egui::Key::PageUp, egui::Modifiers::NONE);
    assert_eq!(
        cursor_index(&app),
        0,
        "clicker previous at the first slide stays"
    );
}

#[test]
fn keyboard_slide_keys_pause_in_edit_mode_and_on_full_page_panels() {
    let (_scratch, mut app, _) = live_show();
    app.edit_mode = true;
    press_key(&mut app, egui::Key::ArrowRight, egui::Modifiers::NONE);
    assert_eq!(cursor_index(&app), 0);
    app.edit_mode = false;
    app.show_settings = true;
    press_key(&mut app, egui::Key::PageDown, egui::Modifiers::NONE);
    assert_eq!(cursor_index(&app), 0);
}

#[test]
fn shift_esc_clears_all_and_plain_esc_from_a_clicker_does_not() {
    let (_scratch, mut app, _) = live_show();
    app.goto_slide(1);
    press_key(&mut app, egui::Key::Escape, egui::Modifiers::NONE);
    assert_eq!(
        app.outputs[0].slide_index,
        Some(1),
        "plain Esc is a clicker's start/stop button and never clears"
    );
    press_key(&mut app, egui::Key::Escape, egui::Modifiers::SHIFT);
    assert_eq!(app.outputs[0].slide_index, None);
    assert_eq!(app.outputs.len(), 1);
}

#[test]
fn remote_next_and_previous_move_the_live_slide() {
    let (_scratch, mut app, _) = live_show();
    queue_remote(&mut app, canticle_remote_server::RemoteAction::Next);
    assert_eq!(cursor_index(&app), 1);
    assert_eq!(app.outputs[0].text, "Second slide");
    queue_remote(&mut app, canticle_remote_server::RemoteAction::Previous);
    assert_eq!(cursor_index(&app), 0);
}

#[test]
fn macros_run_next_previous_clear_slide_and_clear_all() {
    let (_scratch, mut app, _) = live_show();
    run_named_macro(&mut app, vec![right_panel::MacroAction::NextSlide]);
    assert_eq!(cursor_index(&app), 1);
    run_named_macro(&mut app, vec![right_panel::MacroAction::PreviousSlide]);
    assert_eq!(cursor_index(&app), 0);
    app.goto_slide(1);
    run_named_macro(&mut app, vec![right_panel::MacroAction::ClearSlide]);
    assert_eq!(app.outputs[0].slide_index, None);
    app.goto_slide(1);
    assert_eq!(app.outputs[0].slide_index, Some(1));
    run_named_macro(&mut app, vec![right_panel::MacroAction::ClearAll]);
    assert_eq!(app.outputs[0].slide_index, None);
    assert_eq!(app.outputs.len(), 1);
}

#[test]
fn menu_and_midi_next_previous_and_clear_use_the_menu_command_path() {
    // MIDI maps notes onto MenuCommand and then calls `run_menu_command`, the same
    // path as Functions > Next Slide and the Clear shortcuts.
    let (_scratch, mut app, _) = live_show();
    let ctx = egui::Context::default();
    app.run_menu_command(&ctx, menu_bar::MenuCommand::NextSlide);
    assert_eq!(cursor_index(&app), 1);
    app.run_menu_command(&ctx, menu_bar::MenuCommand::PreviousSlide);
    assert_eq!(cursor_index(&app), 0);
    app.goto_slide(1);
    app.run_menu_command(&ctx, menu_bar::MenuCommand::ClearSlide);
    assert_eq!(app.outputs[0].slide_index, None);
    app.goto_slide(1);
    app.run_menu_command(&ctx, menu_bar::MenuCommand::ClearAll);
    assert_eq!(app.outputs[0].slide_index, None);
}

#[test]
fn menu_and_midi_next_pause_in_edit_mode_while_remote_and_macros_still_move() {
    // Inconsistency left as-is: menu/MIDI Next requires presenting (`!edit_mode` and
    // no focused text field). Remote, macros and on-screen buttons do not use that gate.
    let (_scratch, mut app, _) = live_show();
    let ctx = egui::Context::default();
    app.edit_mode = true;
    app.run_menu_command(&ctx, menu_bar::MenuCommand::NextSlide);
    assert_eq!(cursor_index(&app), 0, "menu/MIDI Next is ignored in Edit");
    queue_remote(&mut app, canticle_remote_server::RemoteAction::Next);
    assert_eq!(cursor_index(&app), 1, "remote Next still moves in Edit");
    app.goto_slide(0);
    run_named_macro(&mut app, vec![right_panel::MacroAction::NextSlide]);
    assert_eq!(cursor_index(&app), 1, "a macro Next still moves in Edit");
}

#[test]
fn on_screen_next_previous_and_clear_match_the_same_live_moves() {
    // Transport, Functions and Presenter buttons call the same move/clear methods
    // the keyboard uses. This locks that shared destination.
    let (_scratch, mut app, _) = live_show();
    app.apply_live_command(live_commands::LiveCommand::Next);
    assert_eq!(app.outputs[0].text, "Second slide");
    app.apply_live_command(live_commands::LiveCommand::Previous);
    assert_eq!(app.outputs[0].text, "Add your text");
    app.apply_live_command(live_commands::LiveCommand::Cue(1));
    app.apply_live_command(live_commands::LiveCommand::Clear(ClearLayer::Text));
    assert_eq!(app.outputs[0].slide_index, None);
    app.apply_live_command(live_commands::LiveCommand::Cue(1));
    app.apply_live_command(live_commands::LiveCommand::ClearAll);
    assert_eq!(app.outputs[0].slide_index, None);
    assert_eq!(app.outputs.len(), 1);
}

#[test]
fn shared_live_command_boundary_is_the_path_every_listed_input_uses() {
    let (_scratch, mut app, _) = live_show();
    app.apply_live_command(live_commands::LiveCommand::Cue(1));
    assert_eq!(app.outputs[0].text, "Second slide");
    app.apply_live_command(live_commands::LiveCommand::Previous);
    assert_eq!(app.outputs[0].text, "Add your text");
    app.apply_live_command(live_commands::LiveCommand::Next);
    app.apply_live_command(live_commands::LiveCommand::ClearAll);
    assert_eq!(app.outputs[0].slide_index, None);
}

#[test]
fn remote_still_has_only_next_and_previous() {
    // Inconsistency left as-is: the phone remote cannot cue a slide or clear.
    let (_scratch, mut app, _) = live_show();
    app.apply_live_command(live_commands::LiveCommand::Cue(1));
    queue_remote(&mut app, canticle_remote_server::RemoteAction::Previous);
    assert_eq!(cursor_index(&app), 0);
    assert_eq!(app.outputs[0].slide_index, Some(0));
}

#[test]
fn c_v_and_b_jump_to_chorus_verse_and_bridge_through_the_live_command_boundary() {
    let (_scratch, mut app, _) = app_with_grouped_song();
    assert_eq!(cursor_index(&app), 0);
    press_key(&mut app, egui::Key::V, egui::Modifiers::NONE);
    assert_eq!(cursor_index(&app), 1);
    assert_eq!(app.outputs[0].text, "Amazing grace, how sweet the sound");
    press_key(&mut app, egui::Key::C, egui::Modifiers::NONE);
    assert_eq!(cursor_index(&app), 2);
    assert_eq!(app.outputs[0].text, "How sweet the sound");
    press_key(&mut app, egui::Key::B, egui::Modifiers::NONE);
    assert_eq!(cursor_index(&app), 4);
    assert_eq!(
        app.outputs[0].text,
        "Through many dangers, toils and snares"
    );
}

#[test]
fn repeated_v_cycles_later_verses() {
    let (_scratch, mut app, _) = app_with_grouped_song();
    press_key(&mut app, egui::Key::V, egui::Modifiers::NONE);
    assert_eq!(cursor_index(&app), 1);
    press_key(&mut app, egui::Key::V, egui::Modifiers::NONE);
    assert_eq!(cursor_index(&app), 3);
    assert_eq!(
        app.outputs[0].text,
        "'Twas grace that taught my heart to fear"
    );
    press_key(&mut app, egui::Key::V, egui::Modifiers::NONE);
    assert_eq!(cursor_index(&app), 1, "verses wrap after the last one");
}

#[test]
fn a_missing_group_leaves_the_live_slide_alone() {
    let (_scratch, mut app, _) = grouped_song(&[
        (
            "Verse 1",
            Some("verse"),
            "Amazing grace, how sweet the sound",
        ),
        (
            "Verse 2",
            Some("verse"),
            "'Twas grace that taught my heart to fear",
        ),
    ]);
    press_key(&mut app, egui::Key::C, egui::Modifiers::NONE);
    press_key(&mut app, egui::Key::B, egui::Modifiers::NONE);
    assert_eq!(cursor_index(&app), 0);
    assert_eq!(app.outputs[0].text, "Amazing grace, how sweet the sound");
}

#[test]
fn group_keys_are_ignored_in_edit_mode_with_modifiers_and_in_text_fields() {
    let (_scratch, mut app, _) = app_with_grouped_song();
    app.edit_mode = true;
    press_key(&mut app, egui::Key::V, egui::Modifiers::NONE);
    assert_eq!(cursor_index(&app), 0, "Edit mode keeps V for typing");
    app.edit_mode = false;
    press_key(&mut app, egui::Key::C, egui::Modifiers::COMMAND);
    press_key(&mut app, egui::Key::V, egui::Modifiers::COMMAND);
    press_key(
        &mut app,
        egui::Key::B,
        egui::Modifiers::ALT | egui::Modifiers::COMMAND,
    );
    press_key(&mut app, egui::Key::V, egui::Modifiers::SHIFT);
    assert_eq!(
        cursor_index(&app),
        0,
        "modified C/V/B stay with existing shortcuts"
    );

    let ctx = egui::Context::default();
    let mut field = String::new();
    ctx.run_ui(egui::RawInput::default(), |ui| {
        ui.text_edit_singleline(&mut field).request_focus();
    })
    .drop_without_applying_deltas();
    ctx.run_ui(
        egui::RawInput {
            events: vec![egui::Event::Key {
                key: egui::Key::V,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        },
        |ui| {
            ui.text_edit_singleline(&mut field).request_focus();
            assert!(ui.ctx().text_edit_focused());
            app.handle_show_group_keys(ui);
        },
    )
    .drop_without_applying_deltas();
    assert_eq!(cursor_index(&app), 0, "a focused text field keeps V");
}

fn show_delete_song_modal(ctx: &egui::Context) {
    egui::Modal::new(egui::Id::unique("delete_library_object")).show(ctx, |ui| {
        ui.heading("Delete song?");
        ui.label("Delete “Amazing Grace”?");
    });
}

fn press_key_after_modal(
    ctx: &egui::Context,
    app: &mut CanticleApp,
    key: egui::Key,
    modal_open: bool,
) {
    ctx.run_ui(
        egui::RawInput {
            events: vec![egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        },
        |ui| {
            // Production handles slide/group keys before the delete prompt is drawn,
            // so the gate has to see last frame's modal.
            app.handle_show_slide_keys(ui);
            app.handle_show_group_keys(ui);
            if modal_open {
                show_delete_song_modal(ui.ctx());
            }
        },
    )
    .drop_without_applying_deltas();
}

#[test]
fn slide_and_group_keys_do_not_jump_while_a_modal_prompt_is_open() {
    let (_scratch, mut app, _) = app_with_grouped_song();
    let ctx = egui::Context::default();
    ctx.run_ui(egui::RawInput::default(), |ui| {
        show_delete_song_modal(ui.ctx());
    })
    .drop_without_applying_deltas();
    assert!(
        ctx.memory(|m| m.top_modal_layer().is_some()),
        "the delete prompt is a modal"
    );

    press_key_after_modal(&ctx, &mut app, egui::Key::V, true);
    press_key_after_modal(&ctx, &mut app, egui::Key::C, true);
    press_key_after_modal(&ctx, &mut app, egui::Key::B, true);
    press_key_after_modal(&ctx, &mut app, egui::Key::ArrowRight, true);
    press_key_after_modal(&ctx, &mut app, egui::Key::PageDown, true);
    assert_eq!(
        cursor_index(&app),
        0,
        "C/V/B and arrow/clicker keys must not jump the audience behind a modal"
    );

    ctx.run_ui(egui::RawInput::default(), |_ui| {})
        .drop_without_applying_deltas();
    press_key_after_modal(&ctx, &mut app, egui::Key::V, false);
    assert_eq!(
        cursor_index(&app),
        1,
        "V jumps again after the modal closes"
    );
}

#[test]
fn opening_the_help_checklist_does_not_change_audience_outputs() {
    let (_scratch, mut app, _id) = app_with_show();
    app.goto_slide(1);
    app.assign_output_source(0, app.selected);
    app.outputs[0].clear(ClearLayer::All);
    let outputs_before = app.outputs.len();
    let text_before = app.outputs[0].text.clone();
    let cleared_before = app.outputs[0].cleared_text;
    app.help.open_topic(help_panel::HelpTopic::BlackScreen);
    assert!(app.help.open);
    assert_eq!(app.outputs.len(), outputs_before);
    assert_eq!(app.outputs[0].text, text_before);
    assert_eq!(app.outputs[0].cleared_text, cleared_before);
    app.help.topic = help_panel::HelpTopic::NoSound;
    assert_eq!(app.outputs.len(), outputs_before);
    assert!(
        app.outputs[0].cleared_text,
        "opening Help must not restore a cleared slide"
    );
}

#[test]
fn help_restore_puts_back_each_cleared_output_from_its_own_slide() {
    let (scratch, mut app, worship_id) = app_with_show();
    app.assign_output_source(0, app.selected);
    app.goto_slide(1);
    assert_eq!(app.outputs[0].text, "Second slide");
    let live_source = app.outputs[0].source.clone();
    let live_slide = app.outputs[0].slide_id.clone();
    app.outputs[0].effect = canticle_compositor::effects_paint::EffectKind::Snow;
    app.outputs[0].clear(ClearLayer::All);
    assert_eq!(app.outputs[0].slide_index, None);
    assert_eq!(app.outputs[0].cleared_slide_index, Some(1));
    assert_eq!(
        app.outputs[0].cleared_effect_kind,
        Some(canticle_compositor::effects_paint::EffectKind::Snow)
    );

    let (other_id, _) = library_actions::create_show_with_lyrics(
        &scratch.paths(),
        "How Great Thou Art",
        "O Lord my God, when I in awesome wonder",
        canticle_model::resplit::LyricSplit::WholeSection,
    )
    .unwrap();
    app.refresh_listings().unwrap();
    let other_index = app.listing_index_for_show_id(&other_id).unwrap();
    app.select(other_index);
    assert_ne!(app.listings[app.selected.unwrap()].id, worship_id);

    app.outputs
        .push(OutputWindow::blank(egui::ViewportId::from_hash_of(
            "workflow-output-2",
        )));
    app.assign_output_source(1, app.selected);
    let uncleared_text = app.outputs[1].text.clone();
    let uncleared_source = app.outputs[1].source.clone();
    assert!(!uncleared_text.is_empty());

    app.apply_help_action(help_panel::HelpAction::ShowCurrentSlide);

    assert_eq!(app.outputs[0].source, live_source);
    assert_eq!(app.outputs[0].slide_id, live_slide);
    assert_eq!(app.outputs[0].slide_index, Some(1));
    assert_eq!(app.outputs[0].text, "Second slide");
    assert!(!app.outputs[0].cleared_text);
    assert_eq!(
        app.outputs[0].effect,
        canticle_compositor::effects_paint::EffectKind::Snow
    );
    assert_eq!(app.outputs[1].source, uncleared_source);
    assert_eq!(app.outputs[1].text, uncleared_text);
    assert!(
        !app.outputs[1].cleared_text,
        "restore must not touch an uncleared output"
    );
}

#[test]
fn help_restore_does_not_guess_when_a_cleared_output_has_no_slide() {
    let (_scratch, mut app, _id) = app_with_show();
    app.assign_output_source(0, app.selected);
    app.outputs[0].clear(ClearLayer::Text);
    app.outputs[0].slide_id = None;
    app.outputs[0].cleared_slide_index = None;
    let selected = app.selected;
    app.apply_help_action(help_panel::HelpAction::ShowCurrentSlide);
    assert!(app.outputs[0].text.is_empty());
    assert!(app.outputs[0].cleared_text);
    assert_eq!(app.selected, selected);
}

#[test]
fn help_restore_of_cleared_effect_leaves_slide_text_alone() {
    let (_scratch, mut app, _id) = app_with_show();
    app.assign_output_source(0, app.selected);
    app.goto_slide(1);
    app.outputs[0].effect = canticle_compositor::effects_paint::EffectKind::Stars;
    app.outputs[0].clear(ClearLayer::Effect);
    assert_eq!(app.outputs[0].text, "Second slide");
    assert_eq!(
        app.outputs[0].effect,
        canticle_compositor::effects_paint::EffectKind::None
    );
    app.apply_help_action(help_panel::HelpAction::ShowCurrentSlide);
    assert_eq!(app.outputs[0].text, "Second slide");
    assert_eq!(app.outputs[0].slide_index, Some(1));
    assert_eq!(
        app.outputs[0].effect,
        canticle_compositor::effects_paint::EffectKind::Stars
    );
}

#[test]
fn a_second_effect_clear_keeps_the_original_effect_for_restore() {
    let (_scratch, mut app, _id) = app_with_show();
    app.assign_output_source(0, app.selected);
    app.outputs[0].effect = canticle_compositor::effects_paint::EffectKind::Snow;
    app.outputs[0].clear(ClearLayer::Effect);
    app.outputs[0].clear(ClearLayer::Effect);
    app.outputs[0].clear(ClearLayer::All);
    assert_eq!(
        app.outputs[0].cleared_effect_kind,
        Some(canticle_compositor::effects_paint::EffectKind::Snow)
    );
    app.apply_help_action(help_panel::HelpAction::ShowCurrentSlide);
    assert_eq!(
        app.outputs[0].effect,
        canticle_compositor::effects_paint::EffectKind::Snow
    );
}

#[test]
fn picking_an_effect_after_clear_is_not_replaced_by_restore() {
    let (_scratch, mut app, _id) = app_with_show();
    app.assign_output_source(0, app.selected);
    app.goto_slide(1);
    app.outputs[0].effect = canticle_compositor::effects_paint::EffectKind::Snow;
    app.outputs[0].clear(ClearLayer::Effect);
    app.outputs[0].set_effect(canticle_compositor::effects_paint::EffectKind::Rain);
    assert!(!app.outputs[0].cleared_effect);
    assert_eq!(app.outputs[0].cleared_effect_kind, None);
    app.outputs[0].clear(ClearLayer::Text);
    app.apply_help_action(help_panel::HelpAction::ShowCurrentSlide);
    assert_eq!(app.outputs[0].text, "Second slide");
    assert_eq!(
        app.outputs[0].effect,
        canticle_compositor::effects_paint::EffectKind::Rain,
        "restore must keep the effect picked after Clear"
    );
}
