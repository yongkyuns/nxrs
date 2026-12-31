# Filesystem capacity

Use `std::fs` for normal file operations. `storage::space(path)` queries the
available and total bytes on the mounted filesystem containing that path.

The path identifies the volume; the compiled operating system supplies the
query. NuttX, Linux and macOS share POSIX `statvfs`, and Windows uses
`GetDiskFreeSpaceExW`. Other targets return `Unsupported`. No worker or device
registration is needed. The caller owns any reservation and retention policy.
