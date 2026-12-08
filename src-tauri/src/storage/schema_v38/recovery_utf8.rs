//! Connection-local UTF-8 validation for recovery statements.

use rusqlite::{ffi, Connection};
use std::{ffi::c_int, io::Write, ptr, slice, str, sync::Once};

fn report_unreadable() {
    static REPORTED: Once = Once::new();
    REPORTED.call_once(|| {
        let _ = writeln!(
            std::io::stderr(),
            "PandaCode skipped an unreadable saved value during a database check."
        );
    });
}

/// SQLite supplies the two protected argument values and keeps the byte buffer alive for the
/// callback. Borrow it long enough to validate with Rust's linear UTF-8 decoder.
unsafe extern "C" fn valid_utf8(
    context: *mut ffi::sqlite3_context,
    _: c_int,
    arguments: *mut *mut ffi::sqlite3_value,
) {
    // SAFETY: SQLite calls this only with two arguments. Read the byte count after choosing
    // the text or blob representation, and do not retain the slice or convert the value again.
    unsafe {
        let reject_nul = ffi::sqlite3_value_int(*arguments.add(1)) != 0;
        let value = *arguments;
        let kind = ffi::sqlite3_value_type(value);
        let bytes = match kind {
            ffi::SQLITE_TEXT => ffi::sqlite3_value_text(value),
            ffi::SQLITE_BLOB if reject_nul => ffi::sqlite3_value_blob(value).cast::<u8>(),
            _ => {
                if kind != ffi::SQLITE_NULL {
                    report_unreadable();
                }
                ffi::sqlite3_result_int(context, 0);
                return;
            }
        };
        if bytes.is_null() {
            let db = ffi::sqlite3_context_db_handle(context);
            if ffi::sqlite3_errcode(db) == ffi::SQLITE_NOMEM {
                ffi::sqlite3_result_error_nomem(context);
            } else {
                // SQLite uses a null pointer for an empty blob.
                ffi::sqlite3_result_int(context, c_int::from(kind == ffi::SQLITE_BLOB));
            }
            return;
        }
        let bytes = slice::from_raw_parts(bytes, ffi::sqlite3_value_bytes(value) as usize);
        let valid = str::from_utf8(bytes).is_ok() && (!reject_nul || !bytes.contains(&0));
        if !valid {
            report_unreadable();
        }
        ffi::sqlite3_result_int(context, c_int::from(valid));
    }
}

pub(in crate::storage) fn register_recovery_utf8(db: &Connection) -> rusqlite::Result<()> {
    // SAFETY: The live connection owns this fixed-arity callback, which carries no user data.
    // Use the bundled SQLite API because rusqlite's functions feature is test-only.
    let code = unsafe {
        ffi::sqlite3_create_function_v2(
            db.handle(),
            c"pandacode_valid_utf8".as_ptr(),
            2,
            ffi::SQLITE_UTF8 | ffi::SQLITE_DETERMINISTIC | ffi::SQLITE_DIRECTONLY,
            ptr::null_mut(),
            Some(valid_utf8),
            None,
            None,
            None,
        )
    };
    if code != ffi::SQLITE_OK {
        return Err(rusqlite::Error::SqliteFailure(ffi::Error::new(code), None));
    }
    Ok(())
}
