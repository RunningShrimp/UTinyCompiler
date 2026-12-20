//! r15 card 16: wide string literals `L"..."` (short-wchar, matching the
//! kernel's `-fshort-wchar` and `typedef u16 wchar_t` in linux/nls.h).
//! efi.h passes `L"SecureBoot"` / `L"SetupMode"` to `efi_char16_t *`
//! (`u16 *`); the tokenizer left the `L` prefix as an identifier, giving
//! "expected symbol ," at the call site in every TU including efi.h.

mod common;

use utiny_compiler::{ProjectInput, Session};

use common::lir_testkit::TempProject;

const NATIVE: &str = "c11-native/0.5";

fn manifest_in(p: &TempProject) -> ProjectInput {
    p.write(
        "project.json",
        &format!(
            "{{\"language_profile\":\"{NATIVE}\",\"target\":\"utiny-vm64-v2\",\"files\":[\"main.c\"],\"stdlib\":false}}"
        ),
    );
    ProjectInput::from_manifest_file(p.path().join("project.json")).expect("load manifest")
}

fn check_clean(tag: &str, src: &str) {
    let p = TempProject::new(tag);
    p.write("main.c", src);
    let out = Session::new().check(&manifest_in(&p));
    let msgs: Vec<String> = out
        .diagnostics
        .iter()
        .map(|d| format!("[{}] {}", d.code, d.message))
        .collect();
    assert!(out.ok, "{tag}: check must accept the TU, got: {msgs:?}");
}

#[test]
fn wide_string_literals_parse_as_wchar_arrays() {
    let src = "\
typedef unsigned char u8;
typedef unsigned short u16;
typedef u16 wchar_t;
typedef int efi_status_t;
typedef struct { unsigned long a; } efi_guid_t;
typedef efi_status_t efi_get_variable_t(wchar_t *name, efi_guid_t *vendor,
                                        unsigned int *attr, unsigned long *size,
                                        void *data);
static inline efi_status_t efi_secureboot_mode(efi_get_variable_t *get_var)
{
    u8 secboot, setupmode = 0;
    unsigned long size = sizeof(secboot);
    efi_status_t status = get_var(L\"SecureBoot\", 0, 0, &size, &secboot);
    if (status)
        return status;
    size = sizeof(setupmode);
    get_var(L\"SetupMode\", 0, 0, &size, &setupmode);
    return secboot + setupmode;
}
int main(void) { return efi_secureboot_mode(0); }
";
    check_clean("wide-string-efi", src);
}
