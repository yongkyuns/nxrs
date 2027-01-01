use flash::{Error, Geometry};

#[test]
fn ranges_check_partition_bounds_and_operation_alignment() {
    let geometry = Geometry {
        capacity: 1024,
        program_size: 32,
        erase_size: 256,
    };
    assert_eq!(geometry.check_range(3, 7, 1), Ok(7));
    assert_eq!(geometry.check_range(32, 64, geometry.program_size), Ok(64));
    assert_eq!(geometry.check_range(768, 256, geometry.erase_size), Ok(256));
    assert_eq!(geometry.check_range(1024, 0, 1), Ok(0));
    assert_eq!(geometry.check_range(1023, 2, 1), Err(Error::OutOfBounds));
    assert_eq!(
        geometry.check_range(u32::MAX, 1, 1),
        Err(Error::OutOfBounds)
    );
    assert_eq!(
        geometry.check_range(0, usize::MAX, 1),
        Err(Error::OutOfBounds)
    );
    assert_eq!(
        geometry.check_range(1, 32, geometry.program_size),
        Err(Error::Unaligned)
    );
    assert_eq!(
        geometry.check_range(0, 255, geometry.erase_size),
        Err(Error::Unaligned)
    );
    assert_eq!(geometry.check_range(0, 1, 0), Err(Error::Unaligned));
}
