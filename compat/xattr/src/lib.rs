// zed-async-tar uses this single API. Legacy xattr expects the removed libc::ENOATTR on Linux.
pub use xattr_current::set;
