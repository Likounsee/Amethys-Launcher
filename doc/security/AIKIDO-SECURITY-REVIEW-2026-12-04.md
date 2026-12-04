# Aikido security review — 4 December 2026

This document records the repository-side triage of the 15 findings shown in the Aikido issue feed at 08:43 on 4 December 2026. A finding is not considered closed until a fresh Aikido scan confirms it or the exact finding is reviewed and documented as a false positive.

## Status summary

| Finding | Current assessment | Evidence / remaining work |
|---|---|---|
| CSP response header missing (Critical) | Partially mitigated; host limitation remains | A restrictive browser-enforced CSP meta policy is present in `website/index.html`. GitHub Pages does not expose custom response-header configuration, so this is not equivalent to an HTTP CSP header. A host/proxy change is required for a response header. |
| HSTS missing (High) | Not fixable in the current GitHub Pages configuration | HSTS is an HTTP response header and cannot be set with HTML metadata. Reassess hosting or add a controlled proxy before claiming closure. |
| Insecure CI/CD pipeline (High) | Repository workflows hardened; CI validation pending | Third-party actions are pinned to full commit SHAs; checkout credentials are disabled; manual Pages/release dispatch is restricted to `main`; release artifact downloads use v8 and isolated directories with post-extraction validation. Check the latest Windows/Linux/quality runs before closure. |
| Potential command injection via `Command` API (High) | No shell interpolation found; system-handler PATH lookup removed; fresh Aikido trace still required | `launch_game` passes a canonical executable path directly to `Command::new`, without a shell or interpolated command string. The path is resolved inside the selected installation root and checked as an executable file. Steam launch accepts only a numeric `u32` AppID; `explorer.exe`, `xdg-open` and `gio` are now resolved from fixed OS system directories instead of PATH, and Linux launches receive a sanitized system PATH. This is required game-launch behavior, not shell command construction. Keep open until Aikido confirms the exact taint path; do not disable game launching to silence the rule. |
| CSP directive has no fallback (High) | Repository-side mitigation applied | The CSP defines `default-src 'self'` and explicit resource directives. Re-run the domain scan. |
| RCE in `core_client.rs` (High) | Attack surface reduced; exact finding still requires triage | Runtime Cargo execution was removed. The Core agent path is canonicalized, must be a regular file, and must remain inside the package directory or verified workspace target. The remaining process spawn is intentional application behavior; verify Aikido's exact source-to-sink path. |
| Organization IP allowlist (Medium) | Organization-level recommendation; not changed | This is not a repository code defect. Enabling an IP allowlist without a stable, known administrative network can lock the owner out. Review separately in GitHub organization settings. |
| Anti-clickjacking header (Medium) | Not fixable through GitHub Pages HTML | `frame-ancestors` is ignored in a CSP meta element and `X-Frame-Options` cannot be set through HTML. Requires a host/proxy that controls response headers. |
| Path traversal in desktop settings writer (Critical, newly reported) | Mitigation strengthened in both desktop copies; CI and fresh scan pending | `write_atomic_text_file` previously checked only the final parent after `create_dir_all`, allowing a symlink in an earlier ancestor to redirect creation outside the expected tree. Both `apps/desktop/src/app.rs` and `amethys-boutique/apps/desktop/src/app.rs` now reject symlinks/reparse points and non-directories in every existing ancestor before and after directory creation. A regression test creates a symlink ancestor with a missing child and verifies no outside directory is created. Commits: `6023c6b24a28193bb55c86cf88e3acb81e533bb0`, `5de361253840126a7bf4deff3fc71d8e03b0e771`. This is a path-based std filesystem mitigation, not a guarantee against a hostile concurrent local TOCTOU race. |
| External control of file/path (Medium) | Core launch path is validated; remaining locations need exact lines | Core and CLI resolve executables within canonical installation roots and reject traversal/symlink escapes. The reported `crates/amethys-models/src/lib.rs` path does not exist on the current `main` tree; it may be stale or refer to another revision. Obtain the complete finding locations before further edits. |
| Uncontrolled resource consumption (Medium) | Additional cover memory and directory bounds added; remaining paths need exact trace | Remote catalogue requests have timeouts, same-origin HTTPS redirect limits, compressed/decompressed byte caps and bounded reads. Cover loading now limits encoded files to 32 MiB each and 256 MiB aggregate source data, decoded dimensions to 512×512, decoder allocation to 4 MiB, each directory scan to 4,096 entries, and independently caps retained mipmap chains at 256 MiB (the TextureCache has its own 256 MiB budget). Cover paths and library directories also reject Windows reparse points, not only symbolic links. The two other Aikido locations still need their exact paths/call trees. |
| Improper access control in `amethys-config` (Low) | Partially mitigated; Windows ACL needs confirmation | Unix data directories are created private (0700), existing public directories and symlink roots are rejected. Windows reparse-point roots and ancestors are rejected, but the non-Unix path still relies on the operating system's inherited ACL; verify the exact Aikido path and Windows behavior. |
| Untrusted `current_exe()` (Low) | Mitigated in repository code; scan confirmation pending | The launcher executable path is canonicalized and checked as a regular file before agent discovery. Executable-relative resource directories are canonicalized and constrained to their parent. |
| CLI improper input validation (Low) | Mitigation added; CI validation pending | CLI now uses `args_os`, rejects non-UTF-8 arguments without panicking, and bounds argument count and per-argument size. Regression tests cover each case. |
| Insufficient data authenticity verification (Low) | Open — SHA-256 is integrity, not authenticity | The client verifies file hashes against the HTTPS manifest, but the manifest itself is not signed. A signed manifest (for example Ed25519) needs a protected publisher signing key in Amethys-Catalog CI and a pinned verification key in the launcher. Do not claim this is fixed by SHA-256 alone. |
| CSP permits inline CSS (Low) | Repository-side mitigation applied | Inline style attributes and inline scripts were removed; styles are served from `website/styles.css`; the CSP does not allow `unsafe-inline`. Re-run the domain scan. |

## Website regression

The visual change was introduced in the website source, not by the Pages deploy action:

- Commit `dad7b878e48e75105e3c28e223da5e8fb51fa3b2` introduced the restrained visual override.
- Commit `3b92403e1bb82ecfcbafe5d96d96de500a51feed` refined typography and rounded shapes.
- The Pages workflow copies `website/` and `doc/asset/`; it does not rewrite the design.

The blue/purple visual treatment has been restored while retaining the current page structure. The download links now point to the published v0.3.0 assets, and v0.3.5 is described as in development. The page has a meta CSP, external CSS, no inline styles/scripts, and its GitHub Pages deployment succeeded.

## Validation

- Latest code commit covered by the current validation: `87f6200a07d8e7fb91df53e41f9598c923d1b3c2`.
- Pages deployment for that source: run `47292834039`, succeeded.
- CI run `47292835161`: Ubuntu quality checks completed formatting, Clippy, workspace tests, release build and CLI/IPC/package smoke tests successfully. Desktop library and filesystem-safety tests also succeeded. Windows quality tests, desktop integration and Linux packaging were still running at the last poll.
- Linux desktop package run `47292835232` was still running; Windows desktop run `47292835230` was queued.
- Two intermediate failures were corrected: a test-only `uuid` reference not present in the desktop crate was replaced with a standard-library nonce, then rustfmt's import ordering was applied to the CLI tests. Neither failed run is counted as a passing validation.
- Aikido's later screenshot reports a new Critical path-traversal finding in both desktop `app.rs` copies and a High command-injection finding in `core_client.rs`; these are explicitly tracked above. Both settings writers reject symlink ancestors before and after directory creation, with regression tests in both copies.\n- Follow-up cover hardening is in `apps/desktop/src/covers.rs`: bounded dimensions, decoder allocation, directory iteration and aggregate mipmap storage.\n- Steam URI handler launches now use canonical executables from fixed system directories rather than PATH lookup. The game executable remains separately constrained to the selected installation root.
- CI for earlier commit `d2cac52f3b9a0940d43c3512f0d8693f3725b191` failed only at `cargo fmt --check`; its reported formatting differences were corrected in later commits. Current CI must be checked on the latest `main` commit before claiming validation.

## Closure rule

Do not close the 0.3.5 security/release gate solely because source changes were pushed. Require successful CI and packaging, a fresh Aikido scan, and explicit triage of the findings that GitHub Pages cannot satisfy with response headers or that require signed catalogue metadata.
