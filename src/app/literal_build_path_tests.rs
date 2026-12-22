use super::*;

#[test]
fn a_recovered_save_builds_its_document_after_the_foreground_job_finishes() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    let (workspace, _) = Workspace::restore(dir.path().join("session")).unwrap();
    let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
    app.settings.build_system = "show file".into();
    app.settings.build_systems.push(build::BuildSystem {
        name: "show file".into(),
        shell_cmd: "printf '%s\n' \"$file\"".into(),
        ..Default::default()
    });
    let requested = dir.path().join("requested.py");
    let other = dir.path().join("other.py");
    for path in [&requested, &other] {
        std::fs::write(path, "pass\n").unwrap();
        app.open(&ctx, Some(path.clone()));
        tests::finish_app_job(&mut app, &ctx);
    }
    let info_for = |app: &HeditApp, path: &Path| {
        app.workspace
            .open
            .iter()
            .find(|buffer| buffer.page.info.path.as_deref().map(Path::new) == Some(path))
            .unwrap()
            .page
            .info
            .clone()
    };
    let requested = requested.canonicalize().unwrap();
    let other = other.canonicalize().unwrap();
    let requested_info = info_for(&app, &requested);
    let other_info = info_for(&app, &other);
    let failed = hedit::remote::SaveId::new().unwrap();
    app.build.wait_for_save(&requested_info, failed.clone());
    app.start_test_job(None);
    app.send_test_job_result(Ok(Action::BuildSaveFailed {
        operation: failed,
        failure: hedit::remote::SaveFailure::Definitive("Save rejected.".into()),
    }));
    app.receive(&ctx);
    assert!(app.build.pending.is_none());

    let operation = hedit::remote::SaveId::new().unwrap();
    app.build.wait_for_save(&requested_info, operation.clone());
    app.start_test_job(None);
    app.send_test_job_result(Ok(Action::BuildSaveFailed {
        operation: operation.clone(),
        failure: hedit::remote::SaveFailure::Unconfirmed,
    }));
    app.receive(&ctx);
    assert!(app.build.pending.is_some());
    assert!(app
        .error
        .take()
        .unwrap()
        .contains("Save remains unconfirmed"));

    app.tx
        .send(Ok(Action::Saved {
            view: other_info.id,
            source_revision: other_info.revision,
            info: other_info.clone(),
            operation: None,
        }))
        .unwrap();
    app.tx
        .send(Ok(Action::Saved {
            view: requested_info.id,
            source_revision: requested_info.revision,
            info: requested_info.clone(),
            operation: Some(hedit::remote::SaveId::new().unwrap()),
        }))
        .unwrap();
    app.receive(&ctx);
    assert!(!app.build.running());

    let (foreground, _) = app.start_test_job(None);
    app.tx
        .send(Ok(Action::Saved {
            view: requested_info.id,
            source_revision: requested_info.revision,
            info: requested_info,
            operation: Some(operation),
        }))
        .unwrap();
    app.receive(&ctx);
    assert!(app.jobs.owns(foreground));
    assert!(!app.build.running());
    app.send_test_job_result(Ok(Action::Nothing));
    app.receive(&ctx);
    tests::approve_local_run(&ctx, &mut app, "Run build");

    let deadline = Instant::now() + Duration::from_secs(5);
    while app.build.running() {
        assert!(Instant::now() < deadline);
        app.poll_build(&ctx);
        thread::sleep(Duration::from_millis(5));
    }
    assert!(app
        .build
        .output
        .starts_with(&format!("{}\n", requested.display())));
    assert_eq!(app.active().page.info.id, other_info.id);
}

#[test]
fn build_variables_treat_filename_characters_as_data() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    let (workspace, _) = Workspace::restore(dir.path().join("session")).unwrap();
    let mut app = HeditApp::from_context(&ctx, None, workspace, vec![], vec![]);
    app.settings.build_system = "literal path".into();
    app.settings.build_systems.push(build::BuildSystem {
        name: "literal path".into(),
        shell_cmd: "printf '%s\\n' \"$file\"".into(),
        ..Default::default()
    });
    for name in [
        "literal$HOME.py",
        "literal$(printf EXPANDED).py",
        "literal\"quote.py",
        "literal$file_name.py",
    ] {
        let path = dir.path().join(name);
        std::fs::write(&path, "pass\n").unwrap();
        app.open(&ctx, Some(path.clone()));
        tests::finish_app_job(&mut app, &ctx);
        app.build(&ctx);
        tests::approve_local_run(&ctx, &mut app, "Run build");
        let started = Instant::now();
        while app.build.running() {
            assert!(started.elapsed() < Duration::from_secs(5));
            app.poll_build(&ctx);
            thread::sleep(Duration::from_millis(5));
        }
        let expected = path.canonicalize().unwrap().display().to_string();
        assert!(
            app.build.output.starts_with(&(expected + "\n")),
            "{}",
            app.build.output
        );
    }
}
