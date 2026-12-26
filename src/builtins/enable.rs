//! `enable` builtin.
//!
//! GNU Bash source ownership:
//! - builtins/enable.def (`enable_builtin`)

use crate::executor::builtin_diag::Diag;
use crate::executor::builtin_opt::{BuiltinOpt, OptEvent};
use crate::executor::builtin_table::BuiltinRow;
use crate::shell::var_table::VarTable;
use std::collections::HashMap;
use std::hash::BuildHasher;
use std::io::{self, Write};
use std::path::Path;

const EXECUTION_SUCCESS: i32 = 0;
const EXECUTION_FAILURE: i32 = 1;
/// GNU shell.h EX_BADUSAGE: usage errors exit 2.
const EX_USAGE: i32 = 2;

const DISABLED_BUILTINS: &str = "__RUBASH_DISABLED_BUILTINS";

/// `enable` entry point.
pub(crate) fn execute_with_io_in_dir<'a, W>(
    row: &'a BuiltinRow,
    args: &'a [String],
    env_vars: &mut VarTable,
    _cwd: &Path,
    diag: &mut Diag<'a>,
    stdout: &mut W,
) -> io::Result<i32>
where
    W: Write,
{
    let (list_all, disable, reusable, special_only, delete, load_file, help, operands) = {
        let mut opt = BuiltinOpt::new(row, args, diag, false);
        let mut list_all = false;
        let mut disable = false;
        let mut reusable = false;
        let mut special_only = false;
        let mut delete = false;
        let mut load_file: Option<String> = None;
        let mut help = false;
        loop {
            match opt.next() {
                OptEvent::Opt(b'a') => list_all = true,
                OptEvent::Opt(b'n') => disable = true,
                OptEvent::Opt(b'p') => reusable = true,
                OptEvent::Opt(b's') => special_only = true,
                OptEvent::Opt(b'd') => delete = true,
                // GNU: `-f` takes the rest of the word or the next
                // word as its filename argument (bashgetopt.c).
                OptEvent::OptArg(b'f', value) => load_file = Some(value.to_string()),
                OptEvent::Help => {
                    help = true;
                    break;
                }
                OptEvent::End => break,
                // The row's spec is `"adnpsf:"`: no other option
                // character (and no other argument-taking option)
                // can ever arrive.
                OptEvent::Opt(_) | OptEvent::OptArg(_, _) => {
                    unreachable!("enable spec is \"adnpsf:\"")
                }
            }
        }
        let operands: Vec<&str> = opt.operands().iter().map(String::as_str).collect();
        (
            list_all,
            disable,
            reusable,
            special_only,
            delete,
            load_file,
            help,
            operands,
        )
    };
    if help {
        crate::builtins::help::print_builtin_help(row.name, stdout)?;
        return Ok(EX_USAGE);
    }
    if diag.status() != 0 {
        diag.usage();
        return Ok(diag.status());
    }

    if load_file.is_some() {
        diag.free(format_args!("dynamic builtin loading is not supported"));
        return Ok(EXECUTION_FAILURE);
    }

    // `-p` lists even when operands are present; plain `enable` with no
    // operands lists in every mode.
    if operands.is_empty() || reusable {
        // GNU builtins/enable.def:172-180: the list filter is
        // `AFLAG ? (ENABLED|DISABLED) : NFLAG ? DISABLED : ENABLED`,
        // with SPECIAL OR'd in when `-s` is given — and it applies
        // UNIFORMLY to the full, disabled-only, and special listings
        // alike. The old code had three separate listing branches
        // whose filter rules disagreed: `-an` listed only disabled
        // builtins (empty in a fresh shell) instead of the full
        // listing, `-s` with `-n` ignored the filter, and a disabled
        // special builtin printed as enabled under `-s`
        // (rubash#2938). One filter, applied to every row:
        //   list_some_builtins walks the table; a row prints
        //   `enable name` when it is enabled and ENABLED is in the
        //   filter, `enable -n name` when it is disabled and
        //   DISABLED is in the filter (enable.def:449-466).
        let disabled = disabled_builtins(env_vars);
        let show_enabled = list_all || !disable;
        let show_disabled = list_all || disable;
        // Walk the static builtin table.
        for name in crate::executor::builtin_table::table_builtin_names() {
            if special_only && !is_table_special_builtin(name) {
                continue;
            }
            if disabled.iter().any(|disabled| disabled == name) {
                if show_disabled {
                    writeln!(stdout, "enable -n {name}")?;
                }
            } else if show_enabled {
                writeln!(stdout, "enable {name}")?;
            }
        }
        return Ok(EXECUTION_SUCCESS);
    }

    if delete {
        // Static builtins cannot be unloaded.
        let mut status = EXECUTION_SUCCESS;
        for name in operands {
            if !is_builtin(name) {
                diag.free(format_args!("{name}: not a shell builtin"));
                status = EXECUTION_FAILURE;
            } else {
                diag.free(format_args!("{name}: not dynamically loaded"));
                status = EXECUTION_FAILURE;
            }
        }
        return Ok(status);
    }

    let mut disabled = disabled_builtins(env_vars);
    let mut status = EXECUTION_SUCCESS;
    for name in operands {
        if !is_builtin(name) {
            diag.free(format_args!("{name}: not a shell builtin"));
            status = EXECUTION_FAILURE;
            continue;
        }

        if disable {
            if !disabled.iter().any(|disabled| disabled == name) {
                disabled.push(name.to_string());
            }
        } else {
            disabled.retain(|disabled| disabled != name);
        }
    }
    set_disabled_builtins(env_vars, &disabled);
    Ok(status)
}

/// Change a builtin's enabled state without parsing an `enable` command.
/// Embedding hosts use this for policy defaults before user startup code runs.
pub fn set_disabled(env_vars: &mut VarTable, name: &str, disabled: bool) {
    let mut builtins = disabled_builtins(env_vars);
    if disabled {
        if !builtins.iter().any(|builtin| builtin == name) {
            builtins.push(name.to_string());
        }
    } else {
        builtins.retain(|builtin| builtin != name);
    }
    set_disabled_builtins(env_vars, &builtins);
}

pub fn is_disabled<S: BuildHasher>(env_vars: &HashMap<String, String, S>, name: &str) -> bool {
    disabled_builtins(env_vars)
        .iter()
        .any(|disabled| disabled == name)
}

/// The one reader for the disabled-builtin carrier (the completion
/// candidates in `complete.rs` read through here too).
///
/// The carrier is NEWLINE-joined because `:` is itself a builtin name.
/// Colon-joining would silently un-disable `:` when reading it back.
/// A value inherited in the older colon-joined form is treated as one name;
/// the carrier is rewritten on the first `enable` change.
pub(crate) fn disabled_builtins<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
) -> Vec<String> {
    env_vars
        .get(DISABLED_BUILTINS)
        .map(|value| {
            value
                .split('\n')
                .filter(|name| !name.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn set_disabled_builtins(env_vars: &mut VarTable, disabled: &[String]) {
    if disabled.is_empty() {
        env_vars.remove(DISABLED_BUILTINS);
    } else {
        env_vars.insert(DISABLED_BUILTINS.to_string(), disabled.join("\n"));
    }
}

fn is_builtin(name: &str) -> bool {
    crate::executor::builtin_table::is_table_builtin_name(name)
}

fn is_table_special_builtin(name: &str) -> bool {
    crate::executor::builtin_table::is_table_special_builtin_name(name)
}

