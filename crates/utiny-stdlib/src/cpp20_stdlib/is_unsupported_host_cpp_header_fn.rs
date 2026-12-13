/// Returns `true` for explicitly excluded host-dependent C++ / POSIX / Win32 headers (`SPEC-CPP-001 §4`).
pub fn is_unsupported_host_cpp_header(name: &str) -> bool {
    matches!(
        name,
        "thread"
            | "mutex"
            | "shared_mutex"
            | "condition_variable"
            | "future"
            | "atomic"
            | "latch"
            | "barrier"
            | "semaphore"
            | "stop_token"
            | "fstream"
           | "filesystem"
            // R2 decision 21/25: the <filesystem> virtual registrations are
            // gone; both spellings must be rejected at the profile boundary.
            | "experimental/filesystem"
           | "chrono"
            | "random"
            | "regex"
            | "unistd.h"
            | "fcntl.h"
            | "time.h"
            | "pthread.h"
            | "signal.h"
            | "sys/types.h"
            | "sys/stat.h"
            | "sys/socket.h"
            | "netinet/in.h"
            | "arpa/inet.h"
            | "windows.h"
    )
}
