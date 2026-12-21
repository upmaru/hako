#!/usr/bin/env bash
set -euo pipefail

hako_bin="$1"
manifest_path="$2"
app_root="$3"
store_paths_file="$4"
cmd_invokes_start="$5"
rootfs_base="$6"
launcher_root="$7"

MAX_SYMLINK_HOPS=40
MAX_INTERPRETER_DEPTH=4

# 1. Run /bin/hako validate against the staged manifest.
"$hako_bin" validate --config "$manifest_path"

# 2. If OCI Cmd invokes `start`, require "command" in the manifest.
if [ "$cmd_invokes_start" = "true" ]; then
  if ! jq -e '.command != null' "$manifest_path" >/dev/null; then
    echo "ERROR: hako mkImage: OCI cmd invokes 'start', but manifest ${manifest_path} omits \"command\"" >&2
    exit 1
  fi
fi

# Looks up a single container path whose parent prefix is already symlink-free.
# Prints the matching host path across the shipped image roots or verified Nix store.
lookup_in_roots() {
  local container_path="$1"

  case "$container_path" in
    /nix/store/*)
      local store_root
      store_root="$(printf '%s\n' "$container_path" | cut -d/ -f1-4)"
      if ! grep -qxF -- "$store_root" "$store_paths_file"; then
        return 1
      fi
      if [ -e "$container_path" ] || [ -L "$container_path" ]; then
        printf '%s\n' "$container_path"
        return 0
      fi
      return 1
      ;;
    *)
      local root
      for root in "$app_root" "$launcher_root" "$rootfs_base"; do
        local cand="${root}${container_path}"
        if [ -e "$cand" ] || [ -L "$cand" ]; then
          printf '%s\n' "$cand"
          return 0
        fi
      done
      return 1
      ;;
  esac
}

# Resolves a container-absolute path component-by-component inside the assembled
# image roots (app_root, launcher_root, rootfs_base, and verified Nix store paths),
# expanding both intermediate directory symlinks and final symlinks against the
# container root rather than the build host filesystem.
resolve_in_image() {
  local initial="$1"
  case "$initial" in
    /*) ;;
    *) return 1 ;;
  esac

  local -a queue=()
  local IFS='/'
  local -a raw_parts=()
  read -r -a raw_parts <<< "$initial"
  local part
  for part in "${raw_parts[@]}"; do
    [ -n "$part" ] && queue+=("$part")
  done

  local -a resolved_parts=()
  local hops=0

  while [ "${#queue[@]}" -gt 0 ]; do
    local comp="${queue[0]}"
    if [ "${#queue[@]}" -gt 1 ]; then
      queue=("${queue[@]:1}")
    else
      queue=()
    fi

    case "$comp" in
      ""|".")
        continue
        ;;
      "..")
        if [ "${#resolved_parts[@]}" -gt 0 ]; then
          unset 'resolved_parts[${#resolved_parts[@]}-1]'
          resolved_parts=("${resolved_parts[@]}")
        fi
        continue
        ;;
    esac

    local -a next_parts=(${resolved_parts[@]+"${resolved_parts[@]}"} "$comp")
    local next_path
    next_path="/$(IFS='/'; printf '%s' "${next_parts[*]}")"

    # /nix and /nix/store are synthesized container mount prefixes for shipped store paths.
    if { [ "$next_path" = "/nix" ] || [ "$next_path" = "/nix/store" ]; } && [ "${#queue[@]}" -gt 0 ]; then
      resolved_parts=("${next_parts[@]}")
      continue
    fi

    local host_entry=""
    if ! host_entry="$(lookup_in_roots "$next_path")"; then
      return 1
    fi

    if [ -L "$host_entry" ]; then
      hops=$((hops + 1))
      if [ "$hops" -gt "$MAX_SYMLINK_HOPS" ]; then
        return 1
      fi

      local target
      target="$(readlink "$host_entry")"
      local -a target_parts=()
      IFS='/' read -r -a target_parts <<< "$target"
      local -a filtered_target=()
      local tp
      for tp in "${target_parts[@]}"; do
        [ -n "$tp" ] && filtered_target+=("$tp")
      done

      case "$target" in
        /*)
          resolved_parts=()
          ;;
      esac

      if [ "${#filtered_target[@]}" -gt 0 ] && [ "${#queue[@]}" -gt 0 ]; then
        queue=(${filtered_target[@]+"${filtered_target[@]}"} ${queue[@]+"${queue[@]}"})
      elif [ "${#filtered_target[@]}" -gt 0 ]; then
        queue=(${filtered_target[@]+"${filtered_target[@]}"})
      fi
      continue
    fi

    # If more components remain, ensure this component is a directory in at least one root.
    if [ "${#queue[@]}" -gt 0 ]; then
      if [ ! -d "$host_entry" ]; then
        return 1
      fi
    fi

    resolved_parts=("${next_parts[@]}")
  done

  if [ "${#resolved_parts[@]}" -eq 0 ]; then
    return 1
  fi

  local final_path
  final_path="/$(IFS='/'; printf '%s' "${resolved_parts[*]}")"
  lookup_in_roots "$final_path"
}

check_elf_interpreter() {
  local label="$1"
  local real_file="$2"
  local interp
  interp="$(readelf -lW "$real_file" 2>/dev/null | sed -nE 's/.*\[Requesting program interpreter: ([^]]+)\].*/\1/p' | head -n 1 || true)"

  if [ -z "$interp" ]; then
    # Statically linked ELF binary: no dynamic interpreter required.
    return 0
  fi

  local resolved_interp=""
  if ! resolved_interp="$(resolve_in_image "$interp")" || [ ! -f "$resolved_interp" ]; then
    echo "ERROR: hako exec runnability check failed for ${label}" >&2
    echo "  Missing ELF interpreter in image: ${interp}" >&2
    return 1
  fi
  return 0
}

check_executable() {
  local label="$1"
  local exe_path="$2"
  local depth="${3:-0}"

  if [ "$depth" -gt "$MAX_INTERPRETER_DEPTH" ]; then
    echo "ERROR: hako exec runnability check failed for ${label} (${exe_path})" >&2
    echo "  Script interpreter recursion depth exceeded (max ${MAX_INTERPRETER_DEPTH})" >&2
    return 1
  fi

  local real_file=""
  if ! real_file="$(resolve_in_image "$exe_path")"; then
    echo "ERROR: hako exec runnability check failed for ${label}" >&2
    echo "  Executable does not exist in image: ${exe_path}" >&2
    return 1
  fi

  if [ ! -f "$real_file" ]; then
    echo "ERROR: hako exec runnability check failed for ${label}" >&2
    echo "  Path is not a regular file: ${exe_path}" >&2
    return 1
  fi

  if [ ! -x "$real_file" ]; then
    echo "ERROR: hako exec runnability check failed for ${label}" >&2
    echo "  File is not executable: ${exe_path}" >&2
    return 1
  fi

  # Inspect first 4 bytes to distinguish ELF vs #! script.
  local magic
  magic="$(od -An -tx1 -N4 "$real_file" | tr -d ' \n')"

  case "$magic" in
    7f454c46*)
      check_elf_interpreter "${label} (${exe_path})" "$real_file"
      ;;
    2321*)
      local shebang_line
      shebang_line="$(head -n 1 "$real_file" | tr -d '\r')"
      local shebang_body="${shebang_line#\#!}"
      # Trim leading whitespace and take first token as interpreter path.
      shebang_body="${shebang_body#"${shebang_body%%[![:space:]]*}"}"
      local interp="${shebang_body%%[[:space:]]*}"
      if [ -z "$interp" ]; then
        echo "ERROR: hako exec runnability check failed for ${label} (${exe_path})" >&2
        echo "  Empty #! script interpreter" >&2
        return 1
      fi
      case "$interp" in
        /*) ;;
        *)
          echo "ERROR: hako exec runnability check failed for ${label} (${exe_path})" >&2
          echo "  Script interpreter must be an absolute path: ${interp}" >&2
          return 1
          ;;
      esac
      check_executable "${label} (${exe_path}) script interpreter" "$interp" "$((depth + 1))"
      ;;
    *)
      echo "ERROR: hako exec runnability check failed for ${label} (${exe_path})" >&2
      echo "  File is neither an ELF binary nor a #! script (magic: ${magic})" >&2
      return 1
      ;;
  esac
}

failures=0

cmd_bin="$(jq -r 'if .command != null then .command[0] else empty end' "$manifest_path")"
if [ -n "$cmd_bin" ]; then
  if ! check_executable "command[0]" "$cmd_bin" 0; then
    failures=$((failures + 1))
  fi
fi

pre_count="$(jq -r '(.pre_start // []) | length' "$manifest_path")"
idx=0
while [ "$idx" -lt "$pre_count" ]; do
  pre_bin="$(jq -r --argjson i "$idx" '.pre_start[$i][0]' "$manifest_path")"
  if ! check_executable "pre_start[${idx}][0]" "$pre_bin" 0; then
    failures=$((failures + 1))
  fi
  idx=$((idx + 1))
done

if [ "$failures" -gt 0 ]; then
  echo "ERROR: hako exec runnability check failed with ${failures} error(s)." >&2
  exit 1
fi
