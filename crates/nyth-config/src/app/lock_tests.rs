//! The profile lock is a hard lock in the window too: nothing but the
//! locked profile is activated on the mouse.

use super::*;
use roccat_nyth_profile::config::{ProfileLock, ProfileLockWatch};

#[test]
fn only_the_locked_profile_is_activated() {
    let mut app = super::preview::sample_app(Section::Settings);
    app.profile_lock = ProfileLockWatch::showing(ProfileLock {
        locked_profile: Some(3),
        ..Default::default()
    });

    app.activate_profile_on_device(2);
    assert_eq!(app.worker.in_flight(), 0, "profile 3 is not activated");

    app.activate_profile_on_device(3);
    assert_eq!(app.worker.in_flight(), 1, "the locked profile is");
}
