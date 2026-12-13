// SPDX-License-Identifier: MIT
//! Host compatibility control for the unmodified Unix OpenOptions errors.
//! This deliberately detects the candidate's lost owned payload. It is not a
//! target SDK qualification or a stable-format promise for future Rust releases.

use std::error::Error as _;
use std::fs::{self, OpenOptions};
use std::io::{self, ErrorKind};

#[test]
fn invalid_open_options_expose_an_owned_payload() {
    let path = std::env::temp_dir().join(format!(
        "nxrs-static-open-errors-unused-{}",
        std::process::id()
    ));
    assert!(!path.exists(), "the control needs an absent path");
    let cases = [
        (
            OpenOptions::new().open(&path),
            "must specify at least one of read, write, or append access",
        ),
        (
            OpenOptions::new().create_new(true).open(&path),
            "creating or truncating a file requires write or append access",
        ),
        (
            OpenOptions::new().append(true).truncate(true).open(&path),
            "append and truncate cannot both be enabled",
        ),
        (
            OpenOptions::new().read(true).create_new(true).open(&path),
            "creating or truncating a file requires write or append access",
        ),
    ];
    for (result, message) in cases {
        let mut error = result.unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidInput);
        assert_eq!(error.raw_os_error(), None);
        assert_eq!(error.to_string(), message);
        // source() forwards to the payload's source: it is already None for
        // these string errors, even though get_ref() exposes the payload.
        assert!(error.source().is_none());
        let debug = format!("{error:?}");
        assert_eq!(
            debug,
            format!("Custom {{ kind: InvalidInput, error: {message:?} }}")
        );
        let payload = error.get_ref().expect("baseline has an owned payload");
        assert_eq!(payload.to_string(), message);
        assert!(payload.source().is_none());
        // StringError is private; it is not io::Error. Neither representation
        // should claim a successful downcast to an unrelated public type.
        assert!(payload.downcast_ref::<io::Error>().is_none());
        let payload = error.get_mut().expect("baseline has a mutable payload");
        assert_eq!(payload.to_string(), message);
        assert!(payload.downcast_mut::<io::Error>().is_none());

        let error = error.downcast::<io::Error>().unwrap_err();
        assert_eq!(format!("{error:?}"), debug);
        // Boxing the outer io::Error still succeeds in either representation;
        // it does not recreate an inner payload discarded by the candidate.
        let boxed: Box<dyn std::error::Error + Send + Sync> = Box::new(error);
        let error = boxed.downcast::<io::Error>().unwrap();
        let payload = error.into_inner().expect("baseline yields its payload");
        assert_eq!(payload.to_string(), message);
        let rewrapped = io::Error::new(ErrorKind::InvalidInput, payload);
        assert_eq!(rewrapped.to_string(), message);
        assert!(rewrapped.get_ref().is_some());
    }
    assert!(fs::metadata(path).is_err_and(|e| e.kind() == ErrorKind::NotFound));
}

#[test]
fn caller_owned_errors_keep_mutation_and_successful_downcast() {
    #[derive(Debug, PartialEq)]
    struct Payload(u32);
    impl std::fmt::Display for Payload {
        fn fmt(&self, output: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(output, "payload {}", self.0)
        }
    }
    impl std::error::Error for Payload {}

    let mut error = io::Error::new(ErrorKind::InvalidInput, Payload(7));
    assert_eq!(
        error.get_ref().unwrap().downcast_ref::<Payload>(),
        Some(&Payload(7))
    );
    error
        .get_mut()
        .unwrap()
        .downcast_mut::<Payload>()
        .unwrap()
        .0 = 9;
    assert_eq!(error.to_string(), "payload 9");
    let error = error.downcast::<io::Error>().unwrap_err();
    assert_eq!(error.downcast::<Payload>().unwrap(), Payload(9));

    let error = io::Error::other(Payload(11));
    let payload = error.into_inner().unwrap().downcast::<Payload>().unwrap();
    assert_eq!(*payload, Payload(11));
}
