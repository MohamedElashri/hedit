# Hedit syntax patch

This copy is derived from the published `hayro-syntax` 0.10.0 crate. Its upstream
revision is in `.cargo_vcs_info.json` and its notices are alongside this file.

Hedit adds `Pdf::new_unencrypted` and checks the `Encrypt` key on each traversed
cross-reference table or stream, including hybrid and incremental revisions.
The strict entry point rejects encryption before creating a decryptor and
turns off fallback cross-reference repair. The ordinary upstream constructors
retain their original behavior. The worker tests cover an encrypted PDF with
an empty user password, damaged input and the normal geometry fixture.

The workspace patches only the syntax dependency of the separate worker.
Re-evaluate the patch when Hayro exposes an equivalent strict loading API.
