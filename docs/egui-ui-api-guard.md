# Common egui input API gate

Windows development: run `python scripts/test-egui-ui-api-guard.py` and
`python scripts/check-egui-ui-api-guard.py --offline` before pushing a UI
change. The existing Windows egui compile step invokes both automatically
(the hosted job installs Clippy and Python 3.12; the self-hosted job checks
the installed tools). It does not create an additional CI job.

The production-bin Clippy gate rejects raw egui text-edit constructors outside
the two exact common input owner statements. The scoped policy verifies the
reviewed module path declarations and rejects attempts to suppress the lint or
replace its Cargo configuration/environment. A content receipt covers local
source, known assets, manifests, config, the toolchain and explicit compile
environment entries without logging secret values. The root dep-info is
checked for uncovered local inputs; generated outputs are recorded separately.
A changed receipt forces the root lint to run even when file mtimes are stale.

This is a guard against regressions, not a general sandbox or proof that every
UI design rule is correct. It checks the current Windows x64 production bin,
not all optional feature combinations, dependency macro expansion or the
physical UI. Existing common layout/typography/geometry/Windows tests remain
required. No local Git hook is installed by this change; local automatic
pre-push integration needs a safe exact-commit check when unrelated working
changes are present. No run of the application, deployment or data changes.

When intentionally changing the scope/module path contract (including retiring
the legacy source root), update the reviewed approval list and gate together;
do not regenerate approvals silently. If the dependency closure or config
cannot be verified, the guard fails instead of claiming a successful check.
