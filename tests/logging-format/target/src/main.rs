//! Target-only footprint/capture experiment; the same OS ring exists in every case.
#[cfg(feature = "text")]
mod text;
#[cfg(feature = "compact")]
mod compact;

#[cfg(any(
    all(feature = "text", feature = "compact"),
    all(feature = "text", feature = "native-note"),
    all(feature = "compact", feature = "native-note")
))]
compile_error!("select one experiment logger");

extern "C" {
    fn study_begin() -> i32;
    fn study_end(fd: i32) -> i32;
}

fn main() {
    let fd = unsafe { study_begin() };
    if fd < 0 {
        std::process::exit(2);
    }
    #[cfg(feature = "text")]
    text::emit();
    #[cfg(feature = "compact")]
    compact::emit();
    #[cfg(feature = "native-note")]
    unsafe {
        extern "C" {
            fn study_note_begin() -> i32;
            fn study_note_scalar();
            fn study_note_rich();
            fn study_note_end(fd: i32) -> i32;
        }
        let note_fd = study_note_begin();
        if note_fd < 0 {
            std::process::exit(4);
        }
        study_note_scalar();
        #[cfg(feature = "rich")]
        study_note_rich();
        if study_note_end(note_fd) != 0 {
            std::process::exit(5);
        }
    }
    let result = unsafe { study_end(fd) };
    if result != 0 {
        std::process::exit(3);
    }
}
