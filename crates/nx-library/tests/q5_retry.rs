use nx_library::{Library, TaskState};

#[test]
fn retry_and_skip_leave_no_failures() {
    let mut library = Library::new();
    let failed = library.enqueue_task("export");
    let other = library.enqueue_task("copy");
    library.set_task_progress(failed, 40).unwrap();
    library.fail_task(failed, "DISK").unwrap();
    assert_eq!(library.failure_list(), vec![(failed, "DISK")]);

    library.retry_task(failed).unwrap();
    let retried = library.tasks().find(|task| task.id == failed).unwrap();
    assert_eq!(retried.state, TaskState::Queued);
    assert_eq!(retried.progress.value(), 40);

    library.skip_task(other).unwrap();
    let skipped = library.tasks().find(|task| task.id == other).unwrap();
    assert_eq!(skipped.state, TaskState::Skipped);
    assert!(library.failure_list().is_empty());
}
