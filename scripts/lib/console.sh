#!/usr/bin/env bash
# scripts/lib/console.sh — `giap.sh console`: live stats, charts and logs for this machine and a board.
#
# Sourced by giap.sh, after pond-health.sh and console-collect.sh. Bash 3.2: no associative arrays,
# whole-second read timeouts. One background sampler per host writes files under CS_DIR; the screen
# only reads them, so a slow or lost ssh never stalls the keys.

CS_DIR=""; CS_SEL=0; CS_VIEW=dash; CS_MSG=""; CS_MSG_UNTIL=0
CS_LV_FILTER=all; CS_LV_SEARCH=""; CS_LV_BACK=0
# The highlighted log line, as rows up from the bottom of the window; CS_LV_SEEN is how many lines
# the view had at the last frame, so a paused view can hold still while new lines arrive.
CS_LV_CUR=0; CS_LV_SEEN=0; CS_LV_LINE=""
CS_HOSTS=(); CS_NAMES=(); CS_PIDS=()
CS_LOADED=""

# Block glyphs when the terminal speaks UTF-8, ASCII otherwise; colour only where it means something.
cs_glyphs() {
  case "${LC_ALL:-${LC_CTYPE:-${LANG:-}}}" in
    *UTF-8*|*utf-8*|*UTF8*|*utf8*)
      CS_BLOCKS="▁ ▂ ▃ ▄ ▅ ▆ ▇ █"; CS_FULL="▓"; CS_EMPTY="░"; CS_RULE="─"; CS_DOT="·"
      CS_GLYPH_MOD="█"; CS_GLYPH_KV="▓"; CS_GLYPH_POND="▒"; CS_GLYPH_CACHE="░"; CS_GLYPH_AVAIL="·" ;;
    *)
      CS_BLOCKS=". : - = + * # @"; CS_FULL="#"; CS_EMPTY="."; CS_RULE="-"; CS_DOT="|"
      CS_GLYPH_MOD="#"; CS_GLYPH_KV="="; CS_GLYPH_POND="+"; CS_GLYPH_CACHE="-"; CS_GLYPH_AVAIL="." ;;
  esac
  CS_REV=$'\033[7m'; CS_BOLD=$'\033[1m'; CS_DIM=$'\033[2m'; CS_OFF=$'\033[0m'
  if [ -n "${NO_COLOR:-}" ]; then CS_RED=""; CS_YLW=""
  else CS_RED=$'\033[31m'; CS_YLW=$'\033[33m'; fi
}

# ── charts ───────────────────────────────────────────────────────────────────
# Every chart scales to its own maximum; a flat series draws as its lowest step, never as nothing.
CS_AWK_LIB='
function glyphs() { nb = split(blocks, B, " ") }
function spark(s, w, mx,   n, v, i, out, lv) {
  n = split(s, v, " ")
  if (mx <= 0) for (i = 1; i <= n; i++) if (v[i] + 0 > mx) mx = v[i] + 0
  out = ""
  for (i = n - w + 1; i <= n; i++) {
    if (i < 1 || v[i] == "-" || v[i] == "") { out = out " "; continue }
    lv = (mx > 0) ? int((v[i] / mx) * (nb - 1) + 0.5) + 1 : 1
    if (lv < 1) lv = 1; if (lv > nb) lv = nb
    out = out B[lv]
  }
  return out
}
function hbar(p, w,   f, i, out) {
  if (p < 0) p = 0; if (p > 100) p = 100
  f = int(p * w / 100 + 0.5); out = ""
  for (i = 1; i <= w; i++) out = out (i <= f ? full : empty)
  return out
}
function chart(s, rows, w, mx,   n, v, r, i, out, lv, cell) {
  n = split(s, v, " ")
  if (mx <= 0) for (i = 1; i <= n; i++) if (v[i] + 0 > mx) mx = v[i] + 0
  for (r = rows - 1; r >= 0; r--) {
    out = ""
    for (i = n - w + 1; i <= n; i++) {
      if (i < 1 || v[i] == "-" || mx <= 0) { out = out " "; continue }
      lv = int((v[i] / mx) * rows * nb + 0.5); cell = lv - r * nb
      if (cell >= nb) out = out B[nb]
      else if (cell <= 0) out = out (r == 0 && v[i] > 0 ? B[1] : " ")
      else out = out B[cell]
    }
    print out
  }
}'

# cs_spark <width> <max or 0> <values>: one row of eighth blocks, newest on the right; 0 scales to
# the series' own maximum. <values> is one string of numbers split on any whitespace, "-" for none.
cs_spark() { awk -v blocks="$CS_BLOCKS" -v w="$1" -v mx="$2" -v s="$(printf '%s' "$3" | tr '\n' ' ')" "$CS_AWK_LIB"' BEGIN { glyphs(); print spark(s, w, mx) }'; }
# cs_hbar <percent> <width>
cs_hbar() { awk -v full="$CS_FULL" -v empty="$CS_EMPTY" -v p="$1" -v w="$2" "$CS_AWK_LIB"' BEGIN { print hbar(p, w) }'; }
# cs_chart <rows> <width> <max or 0> <values>: a bar chart <rows> tall, eight steps a row.
cs_chart() {
  awk -v blocks="$CS_BLOCKS" -v rows="$1" -v w="$2" -v mx="$3" -v s="$(printf '%s' "$4" | tr '\n' ' ')" "$CS_AWK_LIB"' BEGIN { glyphs(); chart(s, rows, w, mx) }'
}

# ── sampling ─────────────────────────────────────────────────────────────────

# cs_ssh_opts <host>: batch-mode options, plus a shared connection when the host has none configured.
cs_ssh_opts() {
  printf '%s\n' -o BatchMode=yes -o ConnectTimeout=5 -o ServerAliveInterval=5 -o ServerAliveCountMax=2
  if [ "$(ssh -G "$1" 2>/dev/null | awk '/^controlpath /{ print $2 }')" = none ]; then
    printf '%s\n' -o ControlMaster=auto -o "ControlPath=$HOME/.ssh/giap-console-%C" -o ControlPersist=120
  fi
}

# cs_sample <host or ""> <full> <log name> <lines seen>: one collector run, here or on the host.
cs_sample() {
  local host="$1"; shift
  if [ -z "$host" ]; then
    console_collect "$@"
  else
    # shellcheck disable=SC2046 # one option per line, none with spaces
    cat "$CS_LIB/pond-health.sh" "$CS_LIB/console-collect.sh" \
      | ssh $(cs_ssh_opts "$host") "$host" bash -s -- __giap_console_collect "$@"
  fi
}

# cs_store <dir> <full> < sample: files the screen reads. CPU percentages come from the previous
# raw counters; history keeps the last 300 samples and the log the last 3000 lines.
cs_store() {
  local dir="$1" full="$2" out
  out="$(cat)"
  printf '%s\n' "$out" | grep '^log=' | sed 's/^log=//' >> "$dir/log"
  if [ "$(wc -l < "$dir/log")" -gt 4000 ]; then tail -n 3000 "$dir/log" > "$dir/log.tmp" && mv "$dir/log.tmp" "$dir/log"; fi
  if [ "$full" = 1 ]; then
    printf '%s\n' "$out" | grep '^turn=' | sed 's/^turn=//' > "$dir/turns.tmp" && mv "$dir/turns.tmp" "$dir/turns"
    printf '%s\n' "$out" | grep -vE '^(log|turn)=' > "$dir/full.tmp" && mv "$dir/full.tmp" "$dir/full"
  fi
  {
    printf '%s\n' "$out" | grep -vE '^(log|turn)='
    printf '%s\n' "$out" | grep -E '^(cpu_raw|core_raw_[0-9]+)=' | awk -v prev="$dir/raw.prev" '
      BEGIN { while ((getline l < prev) > 0) { split(l, a, "[= ]"); pt[a[1]] = a[2]; pi[a[1]] = a[3] } }
      { split($0, a, "[= ]"); k = a[1]
        if (!(k in pt)) next
        dt = a[2] - pt[k]; di = a[3] - pi[k]
        p = (dt > 0) ? int(100 * (dt - di) / dt + 0.5) : -1
        if (k == "cpu_raw") { if (p >= 0) print "cpu_pct=" p } else if (p >= 0) cores = cores (cores == "" ? "" : " ") p }
      END { if (cores != "") print "core_pcts=" cores }'
  } > "$dir/fast.tmp"
  printf '%s\n' "$out" | grep -E '^(cpu_raw|core_raw_[0-9]+)=' > "$dir/raw.prev" || true
  mv "$dir/fast.tmp" "$dir/fast"
  awk -F= '
    $1 == "t" { t = $2 } $1 == "cpu_pct" { c = $2 } $1 == "gpu_pct" { g = $2 }
    $1 == "mem_total_kb" { mt = $2 } $1 == "mem_used_kb" { mu = $2 } $1 == "power_VDD_IN" { pw = $2 }
    $1 ~ /^temp_/ && $2 + 0 > tmax { tmax = $2 + 0 }
    END { printf "%s %s %s %s %s %s\n", t, (c == "" ? "-" : c), (g == "" ? "-" : g),
            (mt > 0 ? int(100 * mu / mt + 0.5) : "-"), (pw == "" ? "-" : pw), (tmax > 0 ? tmax : "-") }' "$dir/fast" >> "$dir/hist"
  if [ "$(wc -l < "$dir/hist")" -gt 400 ]; then tail -n 300 "$dir/hist" > "$dir/hist.tmp" && mv "$dir/hist.tmp" "$dir/hist"; fi
}

# cs_sampler <index> <host or "">: about once a second until CS_DIR/stop appears; a full sample
# every fifth. An unreachable host is retried every five seconds and says so.
cs_sampler() {
  local dir="$CS_DIR/h$1" host="$2" tick=0 full name="" seen=0 out start
  mkdir -p "$dir"; : > "$dir/log"; : > "$dir/hist"
  while [ ! -f "$CS_DIR/stop" ]; do
    start="$(date +%s)"
    full=0; [ $((tick % 5)) -eq 0 ] && full=1
    if out="$(cs_sample "$host" "$full" "$name" "$seen" 2>"$dir/err")" && [ -n "$out" ]; then
      printf '%s\n' "$out" | cs_store "$dir" "$full"
      name="$(printf '%s\n' "$out" | sed -n 's/^log_name=//p' | head -1)"
      seen="$(printf '%s\n' "$out" | sed -n 's/^log_seen=//p' | head -1)"
      echo "ok $start" > "$dir/state"
      tick=$((tick + 1))
    else
      echo "down $start $(grep -v '^$' "$dir/err" | tail -1)" > "$dir/state"
      tick=0; sleep 4
    fi
    # The Mac's top already waits a second for its sample.
    if [ -n "$host" ] || [ "$(uname -s)" != Darwin ]; then sleep 1; fi
  done
}

cs_start_samplers() {
  local i=0
  while [ "$i" -lt "${#CS_HOSTS[@]}" ]; do
    # Its own stderr goes nowhere: stopping it would print a job notice over the screen.
    cs_sampler "$i" "${CS_HOSTS[$i]}" 2>/dev/null &
    CS_PIDS[$i]=$!
    i=$((i + 1))
  done
}

cs_stop_samplers() {
  local p
  [ -n "$CS_DIR" ] && : > "$CS_DIR/stop"
  for p in "${CS_PIDS[@]:-}"; do
    [ -n "$p" ] || continue
    pkill -P "$p" 2>/dev/null; kill "$p" 2>/dev/null
  done
  wait 2>/dev/null
}

# cs_load <index>: the host's latest sample as S_<key> variables. Keys are checked before printf -v
# names a variable after them, and values are never evaluated: a board's text stays text.
cs_load() {
  local dir="$CS_DIR/h$1" v k val
  for v in $CS_LOADED; do unset "$v"; done
  CS_LOADED=""
  for f in "$dir/full" "$dir/fast"; do
    [ -f "$f" ] || continue
    while IFS='=' read -r k val; do
      case "$k" in ''|*[!A-Za-z0-9_]*) continue ;; esac
      printf -v "S_$k" '%s' "$val"
      CS_LOADED="$CS_LOADED S_$k"
    done < "$f"
  done
}
cs_get() { local n="S_$1"; printf '%s' "${!n:-}"; }

# ── formatting ───────────────────────────────────────────────────────────────

cs_count() { printf '%s\n' "$1" | wc -w | tr -d ' '; }
cs_gib() { awk -v k="${1:-0}" 'BEGIN { printf "%.1f", k / 1048576 }'; }
cs_mb_fmt() { awk -v m="${1:-0}" 'BEGIN { if (m >= 1024) printf "%.1fG", m / 1024; else printf "%dM", m }'; }
cs_tok_fmt() { awk -v t="${1:-0}" 'BEGIN { if (t >= 1000000) printf "%.1fM", t / 1000000; else if (t >= 1000) printf "%.1fk", t / 1000; else printf "%d", t }'; }
cs_uptime() { awk -v s="${1:-0}" 'BEGIN { d = int(s / 86400); h = int((s % 86400) / 3600); m = int((s % 3600) / 60)
  if (d > 0) printf "%dd %dh", d, h; else printf "%dh %dm", h, m }'; }
cs_rule() { awk -v r="$CS_RULE" -v w="$1" 'BEGIN { for (i = 0; i < w; i++) printf "%s", r }'; }
# cs_clip <width>: each line on stdin cut to <width> visible columns. Escape sequences and the
# continuation bytes of a UTF-8 glyph take no column; a cut line ends with a reset.
cs_clip() {
  LC_ALL=C awk -v w="$1" 'BEGIN { for (i = 128; i < 192; i++) cont = cont sprintf("%c", i); esc = sprintf("%c", 27) }
  { out = ""; n = 0; i = 1; len = length($0); cut = 0
    while (i <= len) {
      c = substr($0, i, 1)
      if (c == esc) { j = i + 1; while (j <= len && substr($0, j, 1) !~ /[A-Za-z]/) j++
        out = out substr($0, i, j - i + 1); i = j + 1; continue }
      if (index(cont, c) == 0) { if (n >= w) { cut = 1; break }; n++ }
      out = out c; i++
    }
    print out (cut ? esc "[0m" : "")
  }'
}

# cs_pad <text> <width>: cut or pad plain text to exactly <width> columns.
cs_pad() { awk -v s="$1" -v w="$2" 'BEGIN { if (length(s) > w) s = substr(s, 1, w); printf "%-" w "s", s }'; }

# cs_loglines <width>: log lines on stdin as time, level and message, cut to <width>, levels coloured.
cs_loglines() {
  awk -v w="$1" -v red="$CS_RED" -v ylw="$CS_YLW" -v off="$CS_OFF" '{
    line = $0
    if ($1 ~ /^[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T/) {
      lvl = $2; rest = $0; sub(/^[^ ]+ +[^ ]+ +/, "", rest)
      line = substr($1, 12, 8) " " sprintf("%-5s", lvl) " " rest
    }
    if (length(line) > w) line = substr(line, 1, w)
    if (red != "" && line ~ /^[0-9:]+ ERROR/) line = red line off
    else if (ylw != "" && line ~ /^[0-9:]+ WARN/) line = ylw line off
    print line
  }'
}

# ── screens ──────────────────────────────────────────────────────────────────

# cs_titlebar <cols> <crumb>: the host tabs, the chosen one raised in reverse video.
cs_titlebar() {
  local cols="$1" crumb="$2" i=0 tabs="" plain="" now
  now="$(date +%H:%M:%S)"
  while [ "$i" -lt "${#CS_NAMES[@]}" ]; do
    if [ "$i" -eq "$CS_SEL" ]; then tabs="$tabs ${CS_REV}${CS_BOLD} ${CS_NAMES[$i]} ${CS_OFF}"
    else tabs="$tabs  ${CS_NAMES[$i]} "; fi
    plain="$plain  ${CS_NAMES[$i]} "
    i=$((i + 1))
  done
  local left=" ${CS_BOLD}GIAP console${CS_OFF}${crumb:+ $crumb}"
  local used=$(( 14 + ${#crumb} + (${#crumb} > 0 ? 1 : 0) + ${#plain} + ${#now} + 1 ))
  local gap=$(( cols - used )); [ "$gap" -gt 0 ] || gap=1
  printf '%s%s%*s%s\n' "$left" "$tabs" "$gap" "" "$now"
  printf '%s%s%s\n' "$CS_DIM" "$(cs_rule "$cols")" "$CS_OFF"
}

cs_hoststate() {
  local st age
  st="$(cat "$CS_DIR/h$CS_SEL/state" 2>/dev/null)"
  case "$st" in
    ok*)   age=$(( $(date +%s) - ${st#ok } )); [ "$age" -gt 10 ] && printf 'last sample %ss ago' "$age" ;;
    down*) printf 'no answer: %s' "$(printf '%s' "$st" | cut -d' ' -f3-)" ;;
    "")    printf 'first sample...' ;;
  esac
}

cs_dashboard() {
  local cols="$1" rows="$2" top n
  top="$(cs_dash_top "$cols")"
  printf '%s\n' "$top"
  n=$(( rows - $(printf '%s\n' "$top" | wc -l) - 2 ))
  [ "$n" -gt 0 ] && tail -n "$n" "$CS_DIR/h$CS_SEL/log" 2>/dev/null | cs_loglines $((cols - 1)) | sed 's/^/ /'
  return 0
}

cs_dash_top() {
  local cols="$1" w os name eng mtp kv pond turns dec ttft prompt draft last
  local cpu gpu mem memt memu tmp pwr hist n i core_line
  os="$(cs_get os)"
  name="${CS_NAMES[$CS_SEL]}"
  cs_titlebar "$cols" ""
  if [ ! -s "$CS_DIR/h$CS_SEL/full" ]; then
    printf ' %s%s%s  %s\n' "$CS_BOLD" "$name" "$CS_OFF" "$(cs_hoststate)"
    return 0
  fi

  # Who and what.
  if [ "$os" = linux ]; then
    printf ' %s%s%s %s %s' "$CS_BOLD" "$(cs_get host)" "$CS_OFF" "$CS_DOT" "$(cs_get board)"
    [ -n "$(cs_get l4t)" ] && printf ' %s L4T %s %s nvmap %s' "$CS_DOT" "$(cs_get l4t)" "$CS_DOT" "$(cs_get nvmap)"
    [ -n "$(cs_get power_mode)" ] && printf ' %s %s' "$CS_DOT" "$(cs_get power_mode)"
    printf ' %s up %s\n' "$CS_DOT" "$(cs_uptime "$(cs_get uptime_s)")"
  elif [ "$os" = macos ]; then
    printf ' %s%s%s %s %s %s %s cores\n' "$CS_BOLD" "$(cs_get host)" "$CS_OFF" "$CS_DOT" "$(cs_get board)" "$CS_DOT" "$(cs_get ncpu)"
  else
    printf ' %s%s%s %s\n' "$CS_BOLD" "$name" "$CS_OFF" "$(cs_hoststate)"
  fi

  # The pond: service, health, process.
  pond="$(cs_get svc)"; [ -n "$pond" ] || { [ "$(cs_get health)" = 200 ] && pond=running || pond="not running"; }
  printf ' pond   %s' "$pond"
  [ -n "$(cs_get port)" ] && printf ' %s :%s health %s' "$CS_DOT" "$(cs_get port)" "$(cs_get health | sed 's/^000$/none/')"
  [ -n "$(cs_get pond_pid)" ] && printf ' %s pid %s %s %s GiB %s %s%% cpu' "$CS_DOT" "$(cs_get pond_pid)" "$CS_DOT" "$(cs_gib "$(cs_get pond_rss_kb)")" "$CS_DOT" "$(cs_get pond_cpu)"
  printf '\n'

  # The model: engine, a failed load, MTP and KV.
  eng="$(cs_get engine)"
  if [ -n "$(cs_get engine_failed)" ]; then eng="$eng ${CS_RED}last load FAILED: $(cs_get engine_failed)${CS_OFF}"; fi
  if [ "$(cs_get mtp_turns)" -gt 0 ] 2>/dev/null; then mtp="MTP $(cs_get mtp_rate)% of drafts over $(cs_get mtp_turns) turns"
  elif [ -n "$(cs_get mtp_failed)" ]; then mtp="${CS_YLW}MTP off: $(cs_get mtp_failed)${CS_OFF}"
  elif [ "$(cs_get mtp_logged)" = true ]; then mtp="MTP not drafting"
  else mtp="MTP unreported"; fi
  kv="KV $(cs_get kv_saved) saved $(cs_get kv_loaded) loaded"
  printf ' model  %s %s %s %s %s %s %s\n\n' "$(cs_get chat_model | sed 's/^$/no model chosen/')" "$CS_DOT" "${eng:-unknown}" "$CS_DOT" "$mtp" "$CS_DOT" "$kv"

  # Turns: decode rate as a chart, the rest as sparklines. Shape is the data; nothing is coloured.
  w=$(( cols - 24 )); [ "$w" -gt 10 ] || w=10
  turns="$CS_DIR/h$CS_SEL/turns"
  if [ -s "$turns" ]; then
    dec="$(awk '{ print $3 }' "$turns" | tr '\n' ' ')"
    ttft="$(awk '{ print ($2 == "-" ? "-" : $2 / 1000) }' "$turns" | tr '\n' ' ')"
    prompt="$(awk '{ print $4 }' "$turns" | tr '\n' ' ')"
    draft="$(awk '{ print ($6 == "-" ? "-" : $6 * 100) }' "$turns" | tr '\n' ' ')"
    last="$(tail -1 "$turns")"
    printf ' %sdecode tok/s%s  last %s  max %s  over %s turns\n' "$CS_BOLD" "$CS_OFF" \
      "$(printf '%s' "$last" | awk '{ printf "%.1f", $3 }')" "$(awk 'BEGIN { m = 0 } $3 + 0 > m { m = $3 + 0 } END { printf "%.1f", m }' "$turns")" "$(wc -l < "$turns" | tr -d ' ')"
    cs_chart 3 "$w" 0 "$dec" | sed 's/^/              /'
    printf ' ttft s       %s  last %s\n' "$(cs_spark "$w" 0 "$ttft")" "$(printf '%s' "$last" | awk '{ printf ($2 == "-" ? "-" : "%.2f"), $2 / 1000 }')"
    printf ' prompt tok   %s  last %s\n' "$(cs_spark "$w" 0 "$prompt")" "$(printf '%s' "$last" | awk '{ print $4 }')"
    if printf '%s' "$draft" | grep -q '[0-9]'; then
      printf ' mtp accept   %s  last %s\n' "$(cs_spark "$w" 100 "$draft")" "$(printf '%s' "$last" | awk '{ print ($6 == "-" ? "-" : int($6 * 100 + 0.5) "%") }')"
    fi
  else
    printf ' %s%s%s\n' "$CS_DIM" "no turns in today's log yet" "$CS_OFF"
  fi
  printf '\n'

  # The machine: bars for now, sparklines for the last minutes.
  hist="$CS_DIR/h$CS_SEL/hist"
  # Wide enough to read a trend, narrow enough that the figures after it still fit.
  n=$(( cols - 74 )); [ "$n" -gt 8 ] || n=8
  cpu="$(cs_get cpu_pct)"; gpu="$(cs_get gpu_pct)"
  memt="$(cs_get mem_total_kb)"; memu="$(cs_get mem_used_kb)"
  mem="$(awk -v t="${memt:-0}" -v u="${memu:-0}" 'BEGIN { print (t > 0 ? int(100 * u / t + 0.5) : 0) }')"
  core_line=""
  if [ -n "$(cs_get core_pcts)" ]; then core_line="  cores $(cs_spark "$(cs_count "$(cs_get core_pcts)")" 100 "$(cs_get core_pcts)")"; fi
  printf ' CPU  %s %3s%%  %s%s\n' "$(cs_hbar "${cpu:-0}" 20)" "${cpu:--}" "$(cs_spark "$n" 100 "$(awk '{ print $2 }' "$hist" 2>/dev/null)")" "$core_line"
  if [ -n "$gpu" ]; then
    printf ' GPU  %s %3s%%  %s%s\n' "$(cs_hbar "$gpu" 20)" "$gpu" "$(cs_spark "$n" 100 "$(awk '{ print $3 }' "$hist" 2>/dev/null)")" \
      "$( [ -n "$(cs_get gpu_mhz)" ] && printf '  %s MHz' "$(cs_get gpu_mhz)")"
  fi
  printf ' RAM  %s %3s%%  %s  %s / %s GiB  swap %s / %s GiB\n' "$(cs_hbar "$mem" 20)" "$mem" \
    "$(cs_spark "$n" 100 "$(awk '{ print $4 }' "$hist" 2>/dev/null)")" \
    "$(cs_gib "$memu")" "$(cs_gib "$memt")" "$(cs_gib "$(cs_get swap_used_kb)")" "$(cs_gib "$(cs_get swap_total_kb)")"
  local mod_mb kv_mb prss_kb mat_kb pnet_kb mus_kb dsk_kb cam_kb cache_kb avail_kb svcs_kb hp=""
  mod_mb="$(cs_get model_mb)"; kv_mb="$(cs_get kv_alloc_mb)"; prss_kb="$(cs_get pond_rss_kb)"
  mat_kb="$(cs_get rss_matter_kb)"; pnet_kb="$(cs_get rss_pondnet_kb)"; mus_kb="$(cs_get rss_music_kb)"
  dsk_kb="$(cs_get rss_desktop_kb)"; cam_kb="$(cs_get rss_camera_kb)"
  cache_kb="$(cs_get mem_cached_kb)"; avail_kb="$(cs_get mem_avail_kb)"
  svcs_kb=$(( ${mat_kb:-0} + ${pnet_kb:-0} + ${mus_kb:-0} + ${dsk_kb:-0} + ${cam_kb:-0} ))
  local hp=""
  [ -n "$mod_mb" ] && [ "$mod_mb" -gt 0 ] && hp="${hp:+$hp $CS_DOT }model $(cs_mb_fmt "$mod_mb")"
  [ -n "$kv_mb" ] && [ "$kv_mb" -gt 0 ] && hp="${hp:+$hp $CS_DOT }KV ${kv_mb}M"
  [ -n "$prss_kb" ] && [ "$prss_kb" -gt 0 ] && hp="${hp:+$hp $CS_DOT }pond $((prss_kb / 1024))M"
  [ "$svcs_kb" -gt 0 ] && hp="${hp:+$hp $CS_DOT }services $((svcs_kb / 1024))M"
  [ -n "$cache_kb" ] && [ "$cache_kb" -gt 0 ] && hp="${hp:+$hp $CS_DOT }cache $((cache_kb / 1024))M"
  [ -n "$avail_kb" ] && [ "$avail_kb" -gt 0 ] && hp="${hp:+$hp $CS_DOT }avail $((avail_kb / 1024))M"
  if [ -n "$hp" ]; then
    printf '      %sholds%s %s  %s(m detail)%s\n' "$CS_DIM" "$CS_OFF" "$hp" "$CS_DIM" "$CS_OFF"
  fi
  if [ -n "$(cs_get ctx_max)" ]; then
    local cmax cused cpct cspark kv_info="" kvt
    cmax="$(cs_get ctx_max)"; cused="$(cs_get ctx_used)"; cpct="$(cs_get ctx_pct)"
    cspark="$(awk '{ print ($4 != "-" && $5 != "-" ? $4 + $5 : ($4 != "-" ? $4 : "-")) }' "$turns" 2>/dev/null | tr '\n' ' ')"
    kvt="$(cs_get kv_type)"; [ -n "$kvt" ] || kvt="q8_0,q8_0"
    if [ -n "$(cs_get kv_alloc_mb)" ]; then
      kv_info="  KV $(cs_get kv_used_mb) / $(cs_get kv_alloc_mb) MiB (${kvt} ${CS_DOT} $(cs_get kv_kib_tok) KiB/tok$( [ -n "$(cs_get kv_budget_mb)" ] && printf ' %s budget %s MiB' "$CS_DOT" "$(cs_get kv_budget_mb)"))"
    fi
    printf ' CTX  %s %3s%%  %s  %s / %s tok%s\n' \
      "$(cs_hbar "${cpct:-0}" 20)" "${cpct:-0}" "$(cs_spark "$n" "$cmax" "${cspark:--}")" \
      "${cused:-0}" "$cmax" "$kv_info"
    local t_sys t_tools t_mem t_msgs t_free chp="" mcp_c mems_c s_chars
    t_sys=1100
    mcp_c="$(cs_get ctx_mcp_cnt)"; [ -n "$mcp_c" ] || mcp_c=1
    mems_c="$(cs_get ctx_memories_cnt)"; [ -n "$mems_c" ] || mems_c=0
    s_chars="$(cs_get ctx_session_chars)"; [ -n "$s_chars" ] || s_chars=0
    t_tools=$(( 3040 + mcp_c * 350 ))
    t_mem=$(( mems_c > 0 ? 650 : 0 ))
    if [ "${cused:-0}" -gt $(( t_sys + t_tools + t_mem )) ]; then
      t_msgs=$(( cused - t_sys - t_tools - t_mem ))
    elif [ "${cused:-0}" -gt 0 ]; then
      t_msgs=$(( s_chars / 4 ))
    else
      t_msgs=0
    fi
    t_free=$(( cmax - cused ))
    [ "$t_free" -lt 0 ] && t_free=0
    [ "$t_msgs" -gt 0 ] && chp="${chp:+$chp $CS_DOT }messages $(cs_tok_fmt "$t_msgs")"
    [ "$t_tools" -gt 0 ] && chp="${chp:+$chp $CS_DOT }tools $(cs_tok_fmt "$t_tools")"
    [ "$t_sys" -gt 0 ] && chp="${chp:+$chp $CS_DOT }sys $(cs_tok_fmt "$t_sys")"
    [ "$t_mem" -gt 0 ] && chp="${chp:+$chp $CS_DOT }memories $(cs_tok_fmt "$t_mem")"
    [ "$t_free" -gt 0 ] && chp="${chp:+$chp $CS_DOT }free $(cs_tok_fmt "$t_free")"
    if [ -n "$chp" ]; then
      printf '      %sholds%s %s  %s(c detail)%s\n' "$CS_DIM" "$CS_OFF" "$chp" "$CS_DIM" "$CS_OFF"
    fi
  fi
  tmp="$(for k in cpu gpu tj; do v="$(cs_get "temp_$k")"; [ -n "$v" ] && printf '%s %s.%sC  ' "$k" "$((v / 10))" "$((v % 10))"; done)"
  pwr="$(cs_get power_VDD_IN)"
  if [ -n "$tmp" ] || [ -n "$pwr" ]; then
    printf ' heat %s' "$tmp"
    [ -n "$pwr" ] && printf ' power %s W %s' "$(awk -v p="$pwr" 'BEGIN { printf "%.1f", p / 1000 }')" "$(cs_spark 16 0 "$(awk '{ print $5 }' "$hist" 2>/dev/null)")"
    [ -n "$(cs_get oc_events)" ] && printf '  over-current %s' "$(cs_get oc_events)"
    printf '\n'
  elif [ "$os" = macos ]; then
    printf ' %sheat and power need sudo on macOS, so they are not shown%s\n' "$CS_DIM" "$CS_OFF"
  fi
  printf '\n'

  printf ' %slog%s %s %s(l to scroll and filter, L for the whole file)%s\n' "$CS_BOLD" "$CS_OFF" "$(cs_rule 3)" "$CS_DIM" "$CS_OFF"
}

# cs_logview_file: the selected host's log through the filter and search, numbered by awk later.
cs_logview_file() {
  local src="$CS_DIR/h$CS_SEL/log"
  case "$CS_LV_FILTER" in
    warn)  grep -aE ' (WARN|ERROR) |"level":"(warn|error)"' "$src" ;;
    trace) grep -aE 'giap::(trace|kv)' "$src" ;;
    turns) grep -aE 'kind="(turn_start|turn_end|inference|tool_result)"' "$src" ;;
    *)     cat "$src" ;;
  esac 2>/dev/null | { if [ -n "$CS_LV_SEARCH" ]; then grep -aiF -- "$CS_LV_SEARCH"; else cat; fi; }
}

cs_lv_body() { local b=$(( $1 - 4 )); [ "$b" -gt 1 ] || b=1; printf '%s' "$b"; }

# cs_lv_sync <rows>: rebuilds the filtered view and settles the window and the highlight on it, in
# this shell rather than the frame's subshell so the positions carry to the next key. While paused
# (scrolled back, or the highlight moved off the newest line) new lines at the end push the window
# back by as many, so the highlighted line stays where the eye left it; trimming the oldest lines
# moves nothing, since the window is counted from the end.
cs_lv_sync() {
  local body total grown shown
  body="$(cs_lv_body "$1")"
  cs_logview_file > "$CS_DIR/view"
  total="$(wc -l < "$CS_DIR/view" | tr -d ' ')"
  grown=$(( total - CS_LV_SEEN ))
  if [ "$grown" -gt 0 ] && [ "$CS_LV_SEEN" -gt 0 ] && { [ "$CS_LV_BACK" -gt 0 ] || [ "$CS_LV_CUR" -gt 0 ]; }; then
    CS_LV_BACK=$(( CS_LV_BACK + grown ))
  fi
  CS_LV_SEEN="$total"
  [ "$CS_LV_BACK" -le $((total - body)) ] || CS_LV_BACK=$(( total > body ? total - body : 0 ))
  shown=$(( total - CS_LV_BACK )); [ "$shown" -le "$body" ] || shown="$body"
  [ "$CS_LV_CUR" -lt "$shown" ] || CS_LV_CUR=$(( shown > 0 ? shown - 1 : 0 ))
}

# cs_lv_move <up|down> <rows>: the highlight one line up or down, scrolling only at the window's edge.
cs_lv_move() {
  local body shown
  body="$(cs_lv_body "$2")"
  shown=$(( CS_LV_SEEN - CS_LV_BACK )); [ "$shown" -le "$body" ] || shown="$body"
  if [ "$1" = up ]; then
    if [ "$CS_LV_CUR" -lt $(( shown - 1 )) ]; then CS_LV_CUR=$(( CS_LV_CUR + 1 ))
    else CS_LV_BACK=$(( CS_LV_BACK + 1 )); fi
  elif [ "$CS_LV_CUR" -gt 0 ]; then CS_LV_CUR=$(( CS_LV_CUR - 1 ))
  elif [ "$CS_LV_BACK" -gt 0 ]; then CS_LV_BACK=$(( CS_LV_BACK - 1 ))
  fi
}

# cs_lv_selected: the highlighted line, whole and as the log wrote it.
cs_lv_selected() { sed -n "$(( CS_LV_SEEN - CS_LV_BACK - CS_LV_CUR ))p" "$CS_DIR/view"; }

# cs_logview <cols> <rows>: reads the view cs_lv_sync wrote. The highlighted line is drawn in
# reverse video across the whole width with a > in the gutter, so it is found at a glance and
# still marked on a terminal without colour; its level colour gives way to the bar.
cs_logview() {
  local cols="$1" rows="$2" body total first last state sel
  body="$(cs_lv_body "$rows")"
  total="$CS_LV_SEEN"
  last=$(( total - CS_LV_BACK )); first=$(( last - body + 1 )); [ "$first" -ge 1 ] || first=1
  sel=$(( last - first + 1 - CS_LV_CUR ))
  if [ "$CS_LV_BACK" -eq 0 ] && [ "$CS_LV_CUR" -eq 0 ]; then state="FOLLOW"; else state="PAUSED"; fi
  cs_titlebar "$cols" "${CS_DOT} log"
  printf ' filter %s%s  search %s  %s  %s%s%s\n' "$CS_BOLD" "$CS_LV_FILTER" "${CS_LV_SEARCH:-none}${CS_OFF}" \
    "$( [ "$total" -gt 0 ] && printf 'lines %s-%s of %s, at %s' "$first" "$last" "$total" "$(( last - CS_LV_CUR ))" || printf 'no lines')" "$CS_REV" "$state" "$CS_OFF"
  [ "$total" -gt 0 ] && sed -n "${first},${last}p" "$CS_DIR/view" | cs_loglines $((cols - 1)) |
    awk -v sel="$sel" -v w=$((cols - 1)) -v rev="$CS_REV" -v off="$CS_OFF" '
      NR == sel { line = $0; gsub(/\033\[[0-9;]*m/, "", line); printf ">%s%-" w "s%s\n", rev, line, off; next }
      { print " " $0 }'
  [ "$total" -gt 0 ] || printf ' %snothing matches%s\n' "$CS_DIM" "$CS_OFF"
}

# cs_lineview <cols>: the highlighted line in full, wrapped, for a line wider than the screen.
cs_lineview() {
  cs_titlebar "$1" "${CS_DOT} log line"
  printf '\n'
  printf '%s\n' "$CS_LV_LINE" | fold -w $(( $1 - 2 )) | sed 's/^/ /'
}

cs_memview() {
  local cols="$1" rows="$2"
  local memt_kb memu_kb mema_kb cache_kb swt_kb swu_kb zt_kb zu_kb ft_kb fu_kb
  local mod_mb kv_mb prss_kb pid mat_kb pnet_kb mus_kb dsk_kb cam_kb
  local cmodel kvt cmax os host board
  memt_kb="$(cs_get mem_total_kb)"; memu_kb="$(cs_get mem_used_kb)"
  mema_kb="$(cs_get mem_avail_kb)"; cache_kb="$(cs_get mem_cached_kb)"
  swt_kb="$(cs_get swap_total_kb)"; swu_kb="$(cs_get swap_used_kb)"
  zt_kb="$(cs_get swap_zram_total_kb)"; zu_kb="$(cs_get swap_zram_used_kb)"
  ft_kb="$(cs_get swap_file_total_kb)"; fu_kb="$(cs_get swap_file_used_kb)"
  mod_mb="$(cs_get model_mb)"; kv_mb="$(cs_get kv_alloc_mb)"
  prss_kb="$(cs_get pond_rss_kb)"; pid="$(cs_get pond_pid)"
  mat_kb="$(cs_get rss_matter_kb)"; pnet_kb="$(cs_get rss_pondnet_kb)"
  mus_kb="$(cs_get rss_music_kb)"; dsk_kb="$(cs_get rss_desktop_kb)"; cam_kb="$(cs_get rss_camera_kb)"
  cmodel="$(cs_get chat_model)"; kvt="$(cs_get kv_type)"; cmax="$(cs_get ctx_max)"
  os="$(cs_get os)"; host="$(cs_get host)"; board="$(cs_get board)"

  local tot_mb=$(( ${memt_kb:-0} / 1024 ))
  local usd_mb=$(( ${memu_kb:-0} / 1024 ))
  local avl_mb=$(( ${mema_kb:-0} / 1024 ))
  local cch_mb=$(( ${cache_kb:-0} / 1024 ))
  local prs_mb=$(( ${prss_kb:-0} / 1024 ))
  local mmb="${mod_mb:-0}"
  local kmb="${kv_mb:-0}"
  local mat_mb=$(( ${mat_kb:-0} / 1024 ))
  local pnet_mb=$(( ${pnet_kb:-0} / 1024 ))
  local mus_mb=$(( ${mus_kb:-0} / 1024 ))
  local dsk_mb=$(( ${dsk_kb:-0} / 1024 ))
  local cam_mb=$(( ${cam_kb:-0} / 1024 ))
  local svc_mb=$(( mat_mb + pnet_mb + mus_mb + dsk_mb + cam_mb ))

  [ -n "$cmodel" ] || cmodel="no model loaded"
  [ -n "$kvt" ] || kvt="q8_0,q8_0"

  local ram_pct=0
  [ "$tot_mb" -gt 0 ] && ram_pct=$(( usd_mb * 100 / tot_mb ))
  cs_titlebar "$cols" "${CS_DOT} memory breakdown"
  printf ' %s%s%s %s %s  %s  RAM %s / %s GiB (%d%%)  %s  Swap %s / %s GiB\n\n' \
    "$CS_BOLD" "$host" "$CS_OFF" "$CS_DOT" "${board:-$os}" "$CS_DOT" \
    "$(cs_gib "$memu_kb")" "$(cs_gib "$memt_kb")" \
    "$ram_pct" "$CS_DOT" \
    "$(cs_gib "$swu_kb")" "$(cs_gib "$swt_kb")"

  local bw=$(( cols - 6 ))
  [ "$bw" -gt 64 ] && bw=64
  [ "$bw" -lt 20 ] && bw=20

  local bar_parts
  bar_parts="$(awk -v tot="$tot_mb" -v w="$bw" \
                  -v m="$mmb" -v kv="$kmb" -v p="$prs_mb" \
                  -v s="$svc_mb" -v c="$cch_mb" -v a="$avl_mb" \
                  -v gm="$CS_GLYPH_MOD" -v gkv="$CS_GLYPH_KV" -v gp="$CS_GLYPH_POND" \
                  -v gc="$CS_GLYPH_CACHE" -v ga="$CS_GLYPH_AVAIL" '
    BEGIN {
      if (tot <= 0) tot = 1
      wm  = int(w * m / tot + 0.5)
      wkv = int(w * kv / tot + 0.5)
      wp  = int(w * p / tot + 0.5)
      ws  = int(w * s / tot + 0.5)
      wc  = int(w * c / tot + 0.5)
      wa  = int(w * a / tot + 0.5)
      rem = w - (wm + wkv + wp + ws + wc)
      if (rem < 0) rem = 0
      if (wa > rem) wa = rem
      out = ""
      for (i = 0; i < wm; i++) out = out gm
      for (i = 0; i < wkv; i++) out = out gkv
      for (i = 0; i < wp; i++) out = out gp
      for (i = 0; i < ws; i++) out = out gp
      for (i = 0; i < wc; i++) out = out gc
      for (i = 0; i < wa; i++) out = out ga
      while (length(out) < w) out = out ga
      print out
    }')"

  printf '  [%s]\n' "$bar_parts"
  printf '  %s%s%s Model  %s%s%s KV  %s%s%s Pond/Svcs  %s%s%s Cache  %s%s%s Avail\n\n' \
    "$CS_BOLD" "$CS_GLYPH_MOD" "$CS_OFF" \
    "$CS_BOLD" "$CS_GLYPH_KV" "$CS_OFF" \
    "$CS_BOLD" "$CS_GLYPH_POND" "$CS_OFF" \
    "$CS_BOLD" "$CS_GLYPH_CACHE" "$CS_OFF" \
    "$CS_BOLD" "$CS_GLYPH_AVAIL" "$CS_OFF"

  printf '  %-22s %10s   %6s   %s\n' "COMPONENT" "RESIDENT" "SHARE" "ROLE & DETAILS"
  printf '  %s\n' "$(cs_rule $(( cols - 4 > 72 ? 72 : cols - 4 )))"

  if [ "$mmb" -gt 0 ]; then
    printf '  %-22s %7d MiB   %5.1f%%   %s (unified VRAM)\n' \
      "LLM Model Weights" "$mmb" \
      "$(awk -v m="$mmb" -v t="$tot_mb" 'BEGIN { printf "%.1f", (t>0? 100*m/t : 0) }')" \
      "$cmodel"
  fi
  if [ "$kmb" -gt 0 ]; then
    printf '  %-22s %7d MiB   %5.1f%%   %s (%s tok, %s)\n' \
      "KV Cache Buffer" "$kmb" \
      "$(awk -v m="$kmb" -v t="$tot_mb" 'BEGIN { printf "%.1f", (t>0? 100*m/t : 0) }')" \
      "Context KV window" "${cmax:-cfg}" "$kvt"
  fi
  if [ "$prs_mb" -gt 0 ]; then
    printf '  %-22s %7d MiB   %5.1f%%   PID %s (engine, SQLite, audio)\n' \
      "Pond Server RSS" "$prs_mb" \
      "$(awk -v m="$prs_mb" -v t="$tot_mb" 'BEGIN { printf "%.1f", (t>0? 100*m/t : 0) }')" \
      "${pid:-active}"
  fi
  if [ "$svc_mb" -gt 0 ]; then
    local svc_names=""
    [ "$mat_mb" -gt 0 ] && svc_names="${svc_names:+$svc_names, }matter ($mat_mb M)"
    [ "$pnet_mb" -gt 0 ] && svc_names="${svc_names:+$svc_names, }pondnet ($pnet_mb M)"
    [ "$cam_mb" -gt 0 ] && svc_names="${svc_names:+$svc_names, }camera ($cam_mb M)"
    [ "$mus_mb" -gt 0 ] && svc_names="${svc_names:+$svc_names, }music ($mus_mb M)"
    [ "$dsk_mb" -gt 0 ] && svc_names="${svc_names:+$svc_names, }desktop ($dsk_mb M)"
    printf '  %-22s %7d MiB   %5.1f%%   %s\n' \
      "Companion Services" "$svc_mb" \
      "$(awk -v m="$svc_mb" -v t="$tot_mb" 'BEGIN { printf "%.1f", (t>0? 100*m/t : 0) }')" \
      "$svc_names"
  fi
  if [ "$cch_mb" -gt 0 ]; then
    printf '  %-22s %7d MiB   %5.1f%%   Reclaimable page/buffer cache\n' \
      "Page Cache & Buffers" "$cch_mb" \
      "$(awk -v m="$cch_mb" -v t="$tot_mb" 'BEGIN { printf "%.1f", (t>0? 100*m/t : 0) }')"
  fi
  if [ "$avl_mb" -gt 0 ]; then
    printf '  %-22s %7d MiB   %5.1f%%   Headroom before swapping\n' \
      "Free & Available Pool" "$avl_mb" \
      "$(awk -v m="$avl_mb" -v t="$tot_mb" 'BEGIN { printf "%.1f", (t>0? 100*m/t : 0) }')"
  fi
  printf '  %s\n' "$(cs_rule $(( cols - 4 > 72 ? 72 : cols - 4 )))"
  printf '  %-22s %7d MiB   %5.1f%%\n\n' "Total Physical RAM" "$tot_mb" "100.0"

  local swt_mb=$(( ${swt_kb:-0} / 1024 ))
  local swu_mb=$(( ${swu_kb:-0} / 1024 ))
  if [ "$swt_mb" -gt 0 ]; then
    local zt_mb=$(( ${zt_kb:-0} / 1024 ))
    local zu_mb=$(( ${zu_kb:-0} / 1024 ))
    local ft_mb=$(( ${ft_kb:-0} / 1024 ))
    local fu_mb=$(( ${fu_kb:-0} / 1024 ))
    printf '  %-22s %10s   %10s   %s\n' "SWAP PARTITION" "ALLOCATED" "USED" "TYPE & STORAGE"
    printf '  %s\n' "$(cs_rule $(( cols - 4 > 72 ? 72 : cols - 4 )))"
    if [ "$zt_mb" -gt 0 ]; then
      printf '  %-22s %7d MiB   %7d MiB   RAM compressed (/dev/zram)\n' \
        "ZRAM Pool" "$zt_mb" "$zu_mb"
    fi
    if [ "$ft_mb" -gt 0 ]; then
      printf '  %-22s %7d MiB   %7d MiB   Disk swap (/swapfile)\n' \
        "Swapfile" "$ft_mb" "$fu_mb"
    fi
    printf '  %s\n' "$(cs_rule $(( cols - 4 > 72 ? 72 : cols - 4 )))"
    local swap_pct=0
    [ "$swt_mb" -gt 0 ] && swap_pct=$(( swu_mb * 100 / swt_mb ))
    printf '  %-22s %7d MiB   %7d MiB   (%d%% utilized)\n' \
      "Total Swap" "$swt_mb" "$swu_mb" "$swap_pct"
  fi
}

cs_ctxview() {
  local cols="$1" rows="$2"
  local cmax cused cpct kvt kv_alloc kv_used kib slmb
  local s_id s_msgs s_chars mems_cnt skills_cnt mcp_cnt
  local host board os model
  local t_sys t_tools t_mem t_msgs t_free t_compact bw bar_parts compact_thresh

  cmax="$(cs_get ctx_max)"; [ -n "$cmax" ] && [ "$cmax" -gt 0 ] || cmax=65536
  cused="$(cs_get ctx_used)"; [ -n "$cused" ] || cused=0
  cpct="$(cs_get ctx_pct)"; [ -n "$cpct" ] || cpct=$(( cmax > 0 ? (cused * 100 / cmax) : 0 ))
  kvt="$(cs_get kv_type)"; [ -n "$kvt" ] || kvt="q8_0,q8_0"
  kv_alloc="$(cs_get kv_alloc_mb)"; kv_used="$(cs_get kv_used_mb)"
  kib="$(cs_get kv_kib_tok)"; [ -n "$kib" ] || kib=4
  slmb="$(cs_get kv_sliding_mb)"; [ -n "$slmb" ] || slmb=11

  s_id="$(cs_get ctx_session_id)"
  s_msgs="$(cs_get ctx_session_msgs)"; [ -n "$s_msgs" ] || s_msgs=0
  s_chars="$(cs_get ctx_session_chars)"; [ -n "$s_chars" ] || s_chars=0
  mems_cnt="$(cs_get ctx_memories_cnt)"; [ -n "$mems_cnt" ] || mems_cnt=0
  skills_cnt="$(cs_get ctx_skills_cnt)"; [ -n "$skills_cnt" ] || skills_cnt=0
  mcp_cnt="$(cs_get ctx_mcp_cnt)"; [ -n "$mcp_cnt" ] || mcp_cnt=1

  host="$(cs_get host)"; board="$(cs_get board)"; os="$(cs_get os)"
  model="$(cs_get chat_model)"; [ -n "$model" ] || model="no model loaded"

  t_sys=1100
  t_tools=$(( 3040 + mcp_cnt * 350 ))
  if [ "$mems_cnt" -gt 0 ]; then
    t_mem=$(( 250 + mems_cnt * 10 ))
    [ "$t_mem" -gt 800 ] && t_mem=800
  else
    t_mem=0
  fi

  if [ "$cused" -gt $(( t_sys + t_tools + t_mem )) ]; then
    t_msgs=$(( cused - t_sys - t_tools - t_mem ))
  elif [ "$cused" -gt 0 ]; then
    t_msgs=$(( s_chars / 4 ))
  else
    t_msgs=0
  fi

  t_free=$(( cmax - cused ))
  [ "$t_free" -lt 0 ] && t_free=0

  compact_thresh=$(( cmax * 8 / 10 ))
  t_compact=$(( compact_thresh - cused ))
  [ "$t_compact" -lt 0 ] && t_compact=0

  cs_titlebar "$cols" "${CS_DOT} context breakdown"
  printf ' %s%s%s %s %s  %s  %d%% used  %s  %s / %s tok  %s  KV %s / %s MiB (%s)\n\n' \
    "$CS_BOLD" "$host" "$CS_OFF" "$CS_DOT" "${board:-$os}" "$CS_DOT" \
    "$cpct" "$CS_DOT" "$(cs_tok_fmt "$cused")" "$(cs_tok_fmt "$cmax")" "$CS_DOT" \
    "${kv_used:-0}" "${kv_alloc:-0}" "$kvt"

  bw=$(( cols - 6 ))
  [ "$bw" -gt 64 ] && bw=64
  [ "$bw" -lt 20 ] && bw=20

  bar_parts="$(awk -v tot="$cmax" -v w="$bw" \
                  -v m="$t_msgs" -v tl="$t_tools" -v s="$t_sys" \
                  -v mem="$t_mem" -v f="$t_free" \
                  -v gm="$CS_GLYPH_MOD" -v gt="$CS_GLYPH_KV" -v gs="$CS_GLYPH_POND" \
                  -v gmem="$CS_GLYPH_CACHE" -v gf="$CS_GLYPH_AVAIL" '
    BEGIN {
      if (tot <= 0) tot = 1
      wm   = int(w * m / tot + 0.5)
      wtl  = int(w * tl / tot + 0.5)
      ws   = int(w * s / tot + 0.5)
      wmem = int(w * mem / tot + 0.5)
      rem = w - (wm + wtl + ws + wmem)
      if (rem < 0) rem = 0
      wf = rem
      out = ""
      for (i = 0; i < wm; i++) out = out gm
      for (i = 0; i < wtl; i++) out = out gt
      for (i = 0; i < ws; i++) out = out gs
      for (i = 0; i < wmem; i++) out = out gmem
      for (i = 0; i < wf; i++) out = out gf
      while (length(out) < w) out = out gf
      print out
    }')"

  printf '  [%s]\n' "$bar_parts"
  printf '  %s%s%s Messages  %s%s%s MCP Tools  %s%s%s System Prompt  %s%s%s Memories  %s%s%s Free Space\n\n' \
    "$CS_BOLD" "$CS_GLYPH_MOD" "$CS_OFF" \
    "$CS_BOLD" "$CS_GLYPH_KV" "$CS_OFF" \
    "$CS_BOLD" "$CS_GLYPH_POND" "$CS_OFF" \
    "$CS_BOLD" "$CS_GLYPH_CACHE" "$CS_OFF" \
    "$CS_BOLD" "$CS_GLYPH_AVAIL" "$CS_OFF"

  printf '  %-24s %10s   %8s   %s\n' "COMPONENT" "TOKENS" "% WINDOW" "ROLE & DETAILS"
  printf '  %s\n' "$(cs_rule $(( cols - 4 > 76 ? 76 : cols - 4 )))"

  if [ "$t_msgs" -gt 0 ]; then
    printf '  %-24s %7s tok   %6.1f%%   %d msgs in session (%d%% of prompt)\n' \
      "Messages (Chat History)" "$(cs_tok_fmt "$t_msgs")" \
      "$(awk -v p="$t_msgs" -v t="$cmax" 'BEGIN { printf "%.1f", (t>0? 100*p/t : 0) }')" \
      "$s_msgs" \
      "$(awk -v p="$t_msgs" -v u="$cused" 'BEGIN { printf "%d", (u>0? 100*p/u + 0.5 : 0) }')"
  fi
  printf '  %-24s %7s tok   %6.1f%%   %d extensions (%d%% of prompt)\n' \
    "MCP Tool Declarations" "$(cs_tok_fmt "$t_tools")" \
    "$(awk -v p="$t_tools" -v t="$cmax" 'BEGIN { printf "%.1f", (t>0? 100*p/t : 0) }')" \
    "$(( 8 + mcp_cnt ))" \
    "$(awk -v p="$t_tools" -v u="$cused" 'BEGIN { printf "%d", (u>0? 100*p/u + 0.5 : 0) }')"
  printf '  %-24s %7s tok   %6.1f%%   Persona & rules (KV prefix cached)\n' \
    "System Prompt" "$(cs_tok_fmt "$t_sys")" \
    "$(awk -v p="$t_sys" -v t="$cmax" 'BEGIN { printf "%.1f", (t>0? 100*p/t : 0) }')"
  if [ "$t_mem" -gt 0 ]; then
    printf '  %-24s %7s tok   %6.1f%%   <system-context> (%d active)\n' \
      "Memory Files & Context" "$(cs_tok_fmt "$t_mem")" \
      "$(awk -v p="$t_mem" -v t="$cmax" 'BEGIN { printf "%.1f", (t>0? 100*p/t : 0) }')" \
      "$mems_cnt"
  fi
  printf '  %s\n' "$(cs_rule $(( cols - 4 > 76 ? 76 : cols - 4 )))"
  printf '  %-24s %7s tok   %6.1f%%   Active KV: ~%d MiB\n' \
    "Context Used" "$(cs_tok_fmt "$cused")" \
    "$(awk -v u="$cused" -v t="$cmax" 'BEGIN { printf "%.1f", (t>0? 100*u/t : 0) }')" \
    "${kv_used:-0}"
  printf '  %-24s %7s tok   %6.1f%%   80%% target (%s until auto-compact)\n' \
    "Autocompact Buffer" "$(cs_tok_fmt "$t_compact")" \
    "$(awk -v b="$t_compact" -v t="$cmax" 'BEGIN { printf "%.1f", (t>0? 100*b/t : 0) }')" \
    "$(cs_tok_fmt "$t_compact")"
  printf '  %-24s %7s tok   %6.1f%%   Unallocated headroom\n' \
    "Free Space" "$(cs_tok_fmt "$t_free")" \
    "$(awk -v f="$t_free" -v t="$cmax" 'BEGIN { printf "%.1f", (t>0? 100*f/t : 0) }')"
  printf '  %s\n' "$(cs_rule $(( cols - 4 > 76 ? 76 : cols - 4 )))"
  printf '  %-24s %7s tok   100.0%%   n_ctx (%s · %s KiB/tok)\n\n' \
    "Total Context Window" "$(cs_tok_fmt "$cmax")" "$kvt" "$kib"

  printf '  > MCP tools:        %d registered extensions (toolkit, vision, memory, weather, knowledge...)\n' "$(( 8 + mcp_cnt ))"
  printf '  > Memory fragments: %d active fragments in vector/system database\n' "$mems_cnt"
  printf '  > Custom skills:    %d active user skills\n' "$skills_cnt"
  if [ -n "$s_id" ]; then
    printf '  > Active session:   %s (%d messages, %d chars)\n' "$s_id" "$s_msgs" "$s_chars"
  fi
  printf '  > Compaction status: %s until auto-compact (hybrid compaction active)\n' "$(cs_tok_fmt "$t_compact")"
}

cs_help() {
  cs_titlebar "$1" "${CS_DOT} keys"
  cat <<EOF

 Everywhere
   q            quit                     tab, 1-9   switch host
   d            doctor on this host      r          restart this host's pond service
   L            the whole log in less    ?          these keys

 Dashboard
   m            live RAM breakdown view
   c            live context breakdown view
   l            open the log view

 Memory view
   m, esc       return to dashboard

 Context view
   c, esc       return to dashboard

 Log view
   up, k / down, j     move the highlight one line           PgUp, b / PgDn, space   one page
   enter               the highlighted line in full          (moving it pauses the view)
   g / G               top / bottom      f                       follow the end again
   a  w  t  u          all, warnings and errors, giap traces, turns
   /                   search (case-insensitive)                 esc    back

 Where the numbers come from
   CPU, RAM and swap: /proc on Linux, top and vm_stat on macOS. GPU: the Jetson's load file,
   or ioreg on a Mac. Heat and power: thermal zones and the INA3221 rails (Jetson only).
   Turns, MTP and KV: the pond's own log, read again every fifth sample.

 Press any key.
EOF
}

cs_footer() {
  local keys
  if [ "$CS_VIEW" = logs ]; then keys=" esc back  arrows/j/k move  enter whole line  PgUp/PgDn page  g/G ends  f follow  a w t u filter  / search  L less  q quit"
  elif [ "$CS_VIEW" = line ]; then keys=" esc/enter back to the log  q quit"
  elif [ "$CS_VIEW" = mem ]; then keys=" esc/m dashboard  r restart pond  d doctor  L less  q quit"
  elif [ "$CS_VIEW" = ctx ]; then keys=" esc/c dashboard  r restart pond  d doctor  L less  q quit"
  else keys=" q quit  tab host  m memory  c context  l logs  L less  d doctor  r restart pond  ? keys"; fi
  if [ -n "$CS_MSG" ] && [ "$(date +%s)" -le "$CS_MSG_UNTIL" ]; then keys=" $CS_MSG"; fi
  printf '%s%s%s' "$CS_REV" "$(cs_pad "$keys" "$1")" "$CS_OFF"
}

# cs_frame: one screen, drawn over the last without clearing, so nothing flickers.
cs_frame() {
  local size rows cols body
  size="$(stty size < /dev/tty 2>/dev/null)"; rows="${size% *}"; cols="${size#* }"
  case "$rows$cols" in ''|*[!0-9]*) rows=24; cols=80 ;; esac
  cs_load "$CS_SEL"
  [ "$CS_VIEW" = logs ] && cs_lv_sync "$rows"
  if [ "$cols" -lt 80 ] || [ "$rows" -lt 20 ]; then
    body=" The console needs at least 80 x 20; this terminal is $cols x $rows."
  else
    case "$CS_VIEW" in
      logs) body="$(cs_logview "$cols" "$rows")" ;;
      line) body="$(cs_lineview "$cols")" ;;
      mem)  body="$(cs_memview "$cols" "$rows")" ;;
      ctx)  body="$(cs_ctxview "$cols" "$rows")" ;;
      help) body="$(cs_help "$cols")" ;;
      *)    body="$(cs_dashboard "$cols" "$rows")" ;;
    esac
  fi
  printf '\033[H%s' "$(printf '%s\n' "$body" | head -n $((rows - 1)) | cs_clip "$cols" | sed $'s/$/\033[K/')"
  printf '\033[J\033[%s;1H%s' "$rows" "$(cs_footer "$cols")"
}

# ── keys and actions ─────────────────────────────────────────────────────────

cs_say() { CS_MSG="$1"; CS_MSG_UNTIL=$(( $(date +%s) + ${2:-6} )); }

# Auto-wrap off: a line wider than the terminal is clipped instead of pushing the screen down.
cs_screen_on()  { printf '\033[?1049h\033[?25l\033[?7l'; stty -echo 2>/dev/null; }
cs_screen_off() { stty echo 2>/dev/null; printf '\033[?7h\033[?25h\033[?1049l'; }

# cs_outside <command...>: run on the ordinary screen, then wait for a key before coming back.
cs_outside() {
  cs_screen_off
  "$@"
  printf '\n  Press any key to return to the console. '
  IFS= read -rsn1 _ < /dev/tty
  cs_screen_on
}

cs_remote() { # <host> <command>: a command on the host with a terminal, from its checkout.
  # shellcheck disable=SC2046
  ssh -t $(cs_ssh_opts "$1" | grep -v BatchMode) "$1" "$2"
}

cs_doctor() {
  local host="${CS_HOSTS[$CS_SEL]}"
  if [ -z "$host" ]; then cs_outside bash "$REPO_ROOT/scripts/giap.sh" doctor
  else cs_outside cs_remote "$host" 'cd "$HOME/goose-in-a-pond" 2>/dev/null || { echo "no checkout at ~/goose-in-a-pond"; exit 1; }; bash scripts/giap.sh doctor'; fi
}

cs_less() {
  local host="${CS_HOSTS[$CS_SEL]}" path
  path="$(cs_get log_path)"
  [ -n "$path" ] || { cs_say "no log path yet; wait for the first sample"; return; }
  if [ -z "$host" ]; then cs_screen_off; less +F "$path"; cs_screen_on
  else cs_screen_off; cs_remote "$host" "less +F $(printf '%q' "$path")"; cs_screen_on; fi
}

# cs_restart: asks first, then says what the service is doing afterwards rather than that it ran.
cs_restart() {
  local host="${CS_HOSTS[$CS_SEL]}" k out
  if [ -z "$(cs_get svc)" ]; then cs_say "${CS_NAMES[$CS_SEL]} runs no pond service to restart"; return; fi
  cs_say "Restart the pond on ${CS_NAMES[$CS_SEL]}? It drops any turn in flight. y to confirm" 30
  cs_frame
  IFS= read -rsn1 k < /dev/tty
  [ "$k" = y ] || [ "$k" = Y ] || { cs_say "not restarted"; return; }
  cs_say "restarting the pond on ${CS_NAMES[$CS_SEL]}..." 30; cs_frame
  # A pond run by agamemnon restarts through the login's sudo rule (giap.sh service-account).
  # shellcheck disable=SC2016  # expanded by the pond host's shell
  local cmd='if grep -qs "^User=agamemnon$" /etc/systemd/system/goose-in-a-pond.service; then sudo -n systemctl restart goose-in-a-pond.service && sleep 2 && echo "service $(systemctl is-active goose-in-a-pond.service)"; else systemctl --user restart goose-in-a-pond.service && sleep 2 && echo "service $(systemctl --user is-active goose-in-a-pond.service)"; fi'
  if [ -z "$host" ]; then out="$(bash -c "$cmd" 2>&1)"
  else
    # shellcheck disable=SC2046
    out="$(ssh $(cs_ssh_opts "$host") "$host" "$cmd" 2>&1)"
  fi
  cs_say "restart on ${CS_NAMES[$CS_SEL]}: $(printf '%s' "$out" | tail -1)" 10
}

# cs_key: one key, or a whole escape sequence, within a second; empty when none came.
cs_key() {
  local k rest
  # NUL as the delimiter, so Enter arrives as a newline rather than as the same nothing a timeout gives.
  IFS= read -rsn1 -d '' -t 1 k < /dev/tty || { printf ''; return; }
  if [ "$k" = $'\033' ]; then
    IFS= read -rsn2 -t 1 rest < /dev/tty || rest=""
    case "$rest" in '[5'|'[6') IFS= read -rsn1 -t 1 _ < /dev/tty ;; esac
    printf 'ESC%s' "$rest"; return
  fi
  # Named, because the caller's $(cs_key) strips a trailing newline down to the timeout's nothing.
  case "$k" in $'\n'|$'\r') printf 'ENTER'; return ;; esac
  printf '%s' "$k"
}

# cs_lv_reset: back to following the newest line, for a new host, filter or search.
cs_lv_reset() { CS_LV_BACK=0; CS_LV_CUR=0; CS_LV_SEEN=0; }

cs_rows() { local s; s="$(stty size < /dev/tty 2>/dev/null)"; s="${s% *}"; case "$s" in ''|*[!0-9]*) s=24 ;; esac; printf '%s' "$s"; }

cs_page() { local s; s="$(stty size < /dev/tty 2>/dev/null)"; printf '%s' $(( ${s% *} - 5 )); }

cs_handle() {
  local k="$1" n="${#CS_HOSTS[@]}"
  case "$CS_VIEW:$k" in
    *:q) return 1 ;;
    help:*) [ -n "$k" ] && CS_VIEW=dash ;;
    line:?*) CS_VIEW=logs ;;
    *:$'\t'|*:ESC'[Z') CS_SEL=$(( (CS_SEL + 1) % n )); cs_lv_reset ;;
    *:[1-9]) [ "$k" -le "$n" ] && { CS_SEL=$((k - 1)); cs_lv_reset; } ;;
    *:'?') CS_VIEW=help ;;
    *:d) cs_doctor ;;
    *:r) cs_restart ;;
    *:L) cs_less ;;
    dash:l) CS_VIEW=logs; cs_lv_reset ;;
    dash:m|dash:M) CS_VIEW=mem ;;
    dash:c|dash:C) CS_VIEW=ctx ;;
    mem:m|mem:M|mem:ESC) CS_VIEW=dash ;;
    ctx:c|ctx:C|ctx:ESC) CS_VIEW=dash ;;
    logs:ESC) CS_VIEW=dash ;;
    logs:ESC'[A'|logs:k) cs_lv_move up "$(cs_rows)" ;;
    logs:ESC'[B'|logs:j) cs_lv_move down "$(cs_rows)" ;;
    logs:ESC'[5'|logs:b) CS_LV_BACK=$((CS_LV_BACK + $(cs_page))) ;;
    logs:ESC'[6'|logs:' ') CS_LV_BACK=$((CS_LV_BACK - $(cs_page))); [ "$CS_LV_BACK" -ge 0 ] || { CS_LV_BACK=0; CS_LV_CUR=0; } ;;
    logs:g) CS_LV_BACK=1000000; CS_LV_CUR=1000000 ;;
    logs:G|logs:f) CS_LV_BACK=0; CS_LV_CUR=0 ;;
    logs:'') : ;;
    logs:ENTER) CS_LV_LINE="$(cs_lv_selected)"; [ -n "$CS_LV_LINE" ] && CS_VIEW=line ;;
    logs:a) CS_LV_FILTER=all; cs_lv_reset ;;
    logs:w) CS_LV_FILTER=warn; cs_lv_reset ;;
    logs:t) CS_LV_FILTER=trace; cs_lv_reset ;;
    logs:u) CS_LV_FILTER=turns; cs_lv_reset ;;
    logs:/) stty echo 2>/dev/null; printf '\033[%s;1H\033[K%s search: ' "$(cs_rows)" "$CS_REV"
            IFS= read -r CS_LV_SEARCH < /dev/tty; printf '%s' "$CS_OFF"; stty -echo 2>/dev/null; cs_lv_reset ;;
  esac
  return 0
}

# ── entry ────────────────────────────────────────────────────────────────────

# cs_hosts [extra host]: this machine, the Jetson the deploy scripts use when ssh knows it, and
# any host named on the command line.
cs_hosts() {
  local alias="${JETSON_HOST:-nano}" here
  here="$(hostname -s 2>/dev/null || hostname)"
  CS_HOSTS=(""); CS_NAMES=("this $( [ "$(uname -s)" = Darwin ] && echo mac || echo host ) ($here)")
  if [ "$(uname -s)" = Darwin ] && grep -qiE "^[[:space:]]*Host[[:space:]]+(.*[[:space:]])?$alias([[:space:]]|$)" "$HOME/.ssh/config" 2>/dev/null; then
    CS_HOSTS+=("$alias"); CS_NAMES+=("$alias")
  fi
  if [ -n "${1:-}" ] && [ "$1" != "$alias" ]; then CS_HOSTS+=("$1"); CS_NAMES+=("$1"); fi
}

# console_main [host] [once]: the console; with once, one sample of <host> (or this machine) drawn
# to stdout without colour.
console_main() {
  CS_LIB="$REPO_ROOT/scripts/lib"
  cs_glyphs
  cs_hosts "${1:-}"
  CS_DIR="$(mktemp -d "${TMPDIR:-/tmp}/giap-console.XXXXXX")"
  if [ "${2:-}" = once ]; then
    [ -z "${1:-}" ] || CS_SEL=$(( ${#CS_HOSTS[@]} - 1 ))
    [ "${CS_HOSTS[$CS_SEL]}" = "${1:-}" ] || CS_SEL=1
    mkdir -p "$CS_DIR/h$CS_SEL"; : > "$CS_DIR/h$CS_SEL/log"; : > "$CS_DIR/h$CS_SEL/hist"
    cs_sample "${1:-}" 1 "" 0 | cs_store "$CS_DIR/h$CS_SEL" 1
    cs_load "$CS_SEL"
    CS_REV=""; CS_BOLD=""; CS_DIM=""; CS_OFF=""; CS_RED=""; CS_YLW=""
    cs_dashboard 100 40
    rm -rf "$CS_DIR"
    return 0
  fi
  if [ ! -t 0 ] || [ ! -t 1 ]; then
    bad "the console needs a terminal; try: bash scripts/giap.sh status"
    rm -rf "$CS_DIR"; return 1
  fi
  trap 'cs_cleanup' EXIT
  trap 'cs_cleanup; exit 130' INT TERM
  # A closed terminal window sends HUP, which would skip the EXIT trap.
  trap 'cs_cleanup; exit 129' HUP
  cs_start_samplers
  cs_screen_on
  cs_say "first samples arrive within a few seconds; ? lists the keys" 5
  local k
  while :; do
    cs_frame
    k="$(cs_key)"
    cs_handle "$k" || break
  done
  # From the menu, the console returns there: its samplers and screen must not outlive it.
  cs_cleanup
  trap - EXIT INT TERM HUP
}

cs_cleanup() {
  [ -n "$CS_DIR" ] || return 0
  cs_stop_samplers
  cs_screen_off
  rm -rf "$CS_DIR"; CS_DIR=""
}
