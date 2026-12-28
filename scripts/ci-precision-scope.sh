#!/usr/bin/env bash
# Route only existing expensive experiments; normal regression jobs always run.
# Unknown changes, missing comparison data and explicit full runs stay full.
set -eu
mode="$1"
base="$2"
recognition_owner=false
boundary_full=true
emit() {
  echo "Precision scope ($mode): $1 ($2)"
  printf 'full=%s\nrecognition_owner=%s\nboundary_full=%s\n' "$1" "$recognition_owner" "$boundary_full" >> "$GITHUB_OUTPUT"
  echo "Full stage/release/research boundary: $boundary_full"
  echo "Recognition suite owned by separate automatic gate: $recognition_owner"
  exit 0
}
case "$mode" in recognition|workbook|learning) ;; *) emit true unknown-mode ;; esac
case "${GITHUB_EVENT_NAME:-}" in push|pull_request) ;; *) emit true explicit-full ;; esac
# MAIN checkpoint jobs are selected without a path filter. Their final
# tree includes deferred commits; the last push diff cannot prove scope.
# The independently scheduled recognition-core job owns the full suite.
if [[ "${CI_MAIN_CHECKPOINT:-}" == true && "${GITHUB_EVENT_NAME:-}" == push && "${GITHUB_REF_NAME:-}" == main ]]; then
  if [[ "$mode" == recognition ]]; then recognition_owner=true; fi
  emit true main-checkpoint
fi
[[ "$base" =~ ^[0-9a-fA-F]{40}$ && "$base" != 0000000000000000000000000000000000000000 ]] || emit true missing-base
if ! git cat-file -e "$base^{commit}" 2>/dev/null; then
  git fetch --no-tags --depth=1 origin "$base" || emit true unavailable-base
fi
if [[ "$GITHUB_EVENT_NAME" == pull_request ]]; then
  [[ "$(git rev-parse HEAD^1 2>/dev/null)" == "$base" ]] || emit true ambiguous-pr-base
fi
changed="$(mktemp)"
trap 'rm -f "$changed"' EXIT
git diff --name-only --no-renames -z "$base" HEAD > "$changed" || emit true diff-failed
[[ -s "$changed" ]] || emit true empty-diff
# Ordinary MAIN development retains correctness and relevant integration.
# Scale, research and repeated timing remain required at the existing
# stage marker, release manifest, PR or explicit full boundary. Unknown
# inputs, fixture/config changes and ambiguous comparisons stay full.
if [[ "$GITHUB_EVENT_NAME" == push && "${GITHUB_REF_NAME:-}" == main ]]; then
  boundary_full=false
  while IFS= read -r -d '' path; do
    case "$path" in
      scripts/recognition-stage.txt|egui-app/Cargo.toml|egui-app/Cargo.lock|egui-app/packaging/*|crates/bando-data-access/resources/state-seed.json|tests/rust-migration/recognition/*) boundary_full=true; break ;;
      egui-app/src/*|src-tauri/src/business_core/*|crates/bando-data-access/src/*|docs/*|scripts/ci-precision-scope.sh|.github/workflows/egui-manual-classification-check.yml|.github/workflows/migration-output.yml|.github/workflows/workflow-performance.yml|.github/workflows/native-workbook-boundary.yml|.github/workflows/freight-sqlite-verify.yml|.github/workflows/egui-compile-gate.yml|.github/workflows/client-name-migration-safety.yml|.github/workflows/egui-unused-code.yml|.github/workflows/cell-navigation-contract.yml|.github/workflows/security-dependency-audit.yml|.github/workflows/security-gitleaks.yml|.github/workflows/ui-terminology.yml|.github/workflows/verify-tauri.yml) ;;
      *) boundary_full=true; break ;;
    esac
  done < "$changed"
fi
# On an ordinary main push with a bounded known diff, the existing
# recognition-core job owns the complete standalone suite if a path
# guarantees its workflow is selected. PR merge diff and explicit runs
# retain independent fallback checks; never assume ownership on uncertainty.
if [[ "$mode" == recognition && "$GITHUB_EVENT_NAME" == push && "${GITHUB_REF_NAME:-}" == main ]]; then
  count=0
  matched=false
  while IFS= read -r -d '' path; do
    count=$((count+1))
    case "$path" in
      src-tauri/src/business_core/*|crates/bando-data-access/*|tests/rust-migration/recognition/*) matched=true ;;
    esac
  done < "$changed"
  if [[ "$matched" == true && "$count" -le 300 ]]; then recognition_owner=true; fi
fi
while IFS= read -r -d '' path; do
  # CI routing/cache configuration is not an engine or fixture input.
  # Only explicitly reviewed CI files qualify; unknown paths stay full.
  if [[ "$mode" == recognition || "$mode" == learning ]]; then
    case "$path" in
      .github/workflows/egui-manual-classification-check.yml|.github/workflows/migration-output.yml|.github/workflows/workflow-performance.yml|.github/workflows/native-workbook-boundary.yml|.github/workflows/freight-sqlite-verify.yml|.github/workflows/egui-compile-gate.yml|.github/workflows/client-name-migration-safety.yml|.github/workflows/egui-unused-code.yml|.github/workflows/cell-navigation-contract.yml|.github/workflows/security-dependency-audit.yml|.github/workflows/security-gitleaks.yml|.github/workflows/ui-terminology.yml|.github/workflows/verify-tauri.yml|scripts/ci-precision-scope.sh|docs/*) continue ;;
    esac
  fi
  # Only ordinary MAIN workbook runs may ignore these independent paths.
  # The workbook workflow and this classifier remain full boundaries.
  if [[ "$mode" == workbook && "$GITHUB_EVENT_NAME" == push && "${GITHUB_REF_NAME:-}" == main && "$boundary_full" == false ]]; then
    case "$path" in
      egui-app/src/theme.rs|egui-app/src/typography.rs|egui-app/src/layout.rs|egui-app/src/ui_primitives.rs|\
      .github/workflows/egui-manual-classification-check.yml|.github/workflows/migration-output.yml|.github/workflows/workflow-performance.yml|.github/workflows/freight-sqlite-verify.yml|.github/workflows/egui-compile-gate.yml|.github/workflows/client-name-migration-safety.yml|.github/workflows/egui-unused-code.yml|.github/workflows/cell-navigation-contract.yml|.github/workflows/security-dependency-audit.yml|.github/workflows/security-gitleaks.yml|.github/workflows/ui-terminology.yml|.github/workflows/verify-tauri.yml) continue ;;
    esac
  fi
  case "$mode:$path" in
    # Only inspected presentation-only modules are independent of the
    # native learning worker, frozen replay, catalog and SQLite ledger.
    # All other app, engine, shared DB, fixture and config paths stay full.
    learning:egui-app/src/theme.rs|learning:egui-app/src/typography.rs|learning:egui-app/src/layout.rs|learning:egui-app/src/ui_primitives.rs) ;;

    # Standalone recognition crate imports the three shared files below,
    # its own engine/fixtures and seed; it does not link the app/data crate.
    recognition:src-tauri/src/business_core/rules/catalog_membership.rs|recognition:crates/bando-data-access/src/business_core/rules/catalog_membership.rs) emit true recognition-dependency ;;
    recognition:crates/bando-data-access/src/business_core/output/*|recognition:crates/bando-data-access/src/business_core/rules/*) ;;
    recognition:crates/bando-data-access/src/business_core/*) emit true recognition-dependency ;;
    recognition:egui-app/src/*|recognition:crates/bando-data-access/src/*|recognition:src-tauri/src/business_core/output/*|recognition:src-tauri/src/business_core/rules/*|recognition:docs/*) ;;
    # These UI-only workbook entry points are not used by the isolated
    # aggregate benchmarks. Shared DB, gateway and other changes stay full.
    workbook:egui-app/src/client_master.rs|workbook:egui-app/src/client_manager.rs|workbook:egui-app/src/product_excel_ui.rs|workbook:docs/*) ;;
    *) emit true related-or-unknown ;;
  esac
done < "$changed"
emit false only-known-unrelated-paths
