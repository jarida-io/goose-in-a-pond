#!/usr/bin/env bash
# scripts/lib/install-build.sh — Submodule init and cargo build
#
# Provides: init_submodules(), build_server(), build_network_helper()
# Sourced by install.sh — not meant to be run directly.

# ── Goose submodule ──────────────────────────────────────────────────────────
init_submodules() {
  step "2" "Goose submodule"

  cd "$REPO_DIR" || return
  if [ -f "goose/Cargo.toml" ]; then
    success "Goose submodule already present"
    S_SUBMODULE="ok"
  else
    log "Initializing goose submodule (first time)..."
    if git submodule update --init --recursive; then
      if [ -f "goose/Cargo.toml" ]; then
        success "Goose submodule initialized"
        S_SUBMODULE="ok"
      else
        error "Submodule init completed but goose/Cargo.toml not found"
        S_SUBMODULE="failed"
      fi
    else
      error "Submodule init failed -- check git remote access"
      # shellcheck disable=SC2034  # read by print_summary in install-common.sh
      S_SUBMODULE="failed"
    fi
  fi
}

# ── Build pond-server ────────────────────────────────────────────────────────
build_server() {
  local step_label
  case "$MODE" in
    dev)        step_label="Building pond-server (dev)" ;;
    minimal)    step_label="Building pond-server (minimal)" ;;
    production) step_label="Building pond-server (release)" ;;
    jetson)     step_label="Building pond-server (Jetson release)" ;;
    *)          step_label="Building pond-server" ;;
  esac

  step "4" "$step_label"

  cd "$REPO_DIR" || return

  # Determine build profile
  local release_flag=""
  BUILD_PROFILE="debug"
  if [ "$MODE" = "production" ] || [ "$MODE" = "jetson" ] || [ "$MODE" = "minimal" ]; then
    release_flag="--release"
    BUILD_PROFILE="release"
  fi

  # Determine cargo features
  local features=""
  if [ "$MODE" = "jetson" ] && [ "$HAS_CUDA" = true ]; then
    features="--features $RELEASE_BUILD_CUDA_FEATURES"
    log "CUDA detected -- enabling GPU acceleration"
  fi

  # SQLX_OFFLINE for Jetson cross-compile compatibility
  local env_prefix=""
  if [ "$MODE" = "jetson" ]; then
    env_prefix="SQLX_OFFLINE=true"
    if [ "$HAS_CUDA" = true ]; then
      # Jetson does not provide nvidia-smi for Candle capability detection.
      env_prefix="$env_prefix CMAKE_CUDA_ARCHITECTURES=87 CUDA_COMPUTE_CAP=87"
    fi
  fi

  # Full workspace or server-only
  if [ "$FULL_BUILD" = true ]; then
    log "Full workspace build (includes Goose -- may take 10+ minutes first time)..."
    if eval "$env_prefix cargo build --workspace $release_flag $features" 2>&1 | tail -5; then
      success "Full workspace built"
      S_BUILD="ok"
    else
      warn "Full build failed -- falling back to server-only build"
      FULL_BUILD=false
    fi
  fi

  if [ "$FULL_BUILD" != true ]; then
    log "Building server crates..."
    local server_build="$env_prefix cargo build -p pond-core -p pond-infra -p pond-api -p pond-server $release_flag $features"
    # The release build giap.sh and the Jetson deploy run, so a later update reuses this one's work.
    if [ -n "$release_flag" ]; then
      server_build="$(release_build_cmd "${features#--features }")"
    fi
    if eval "$server_build" 2>&1 | tail -5; then
      success "pond-server built (${BUILD_PROFILE})"
      S_BUILD="ok"
    else
      error "Build failed -- check compiler output above"
      S_BUILD="failed"
    fi
  fi
  if [ "$S_BUILD" = "ok" ]; then
    build_network_helper
  fi

}

# The remote-access helper, built with the Go `giap.sh go` found or downloaded, on PATH or not.
# Without one the pond still runs with remote access off, as after `giap.sh build`.
build_network_helper() {
  local go_mod="$REPO_DIR/native/pondnet/go.mod" need
  if ! go_use_repo "$go_mod" >/dev/null 2>&1; then
    need="$(go_required_version "$go_mod")" || need="?"
    warn "No Go $need or newer -- the remote-access helper (pondnet) was not built, so remote access stays off"
    log "To add it: bash scripts/giap.sh go, then bash scripts/build-network-helper.sh target/$BUILD_PROFILE"
    S_HELPER="missing"
    return 0
  fi
  if bash "$REPO_DIR/scripts/build-network-helper.sh" "$REPO_DIR/target/$BUILD_PROFILE"; then
    S_HELPER="ok"
  else
    error "Bundled networking helper build failed"
    # shellcheck disable=SC2034  # read by print_summary in install-common.sh
    S_HELPER="failed"
    S_BUILD="failed"
  fi
}
