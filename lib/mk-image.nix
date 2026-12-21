{
  pkgs,
  nix2container,
  launcher,
}:

let
  inherit (pkgs) lib;

  # Normalize env argument: accept either a list of "KEY=VALUE" strings
  # or an attribute set { KEY = "VALUE"; }.
  normalizeEnv =
    env:
    if builtins.isAttrs env then
      lib.mapAttrsToList (k: v: "${k}=${toString v}") env
    else
      env;

  # Merge default env entries with user-supplied env entries so user keys win.
  mergeEnv =
    defaults: overrides:
    let
      parseKey = s: builtins.head (lib.splitString "=" s);
      overrideKeys = map parseKey overrides;
      filteredDefaults = builtins.filter (entry: !(builtins.elem (parseKey entry) overrideKeys)) defaults;
    in
    filteredDefaults ++ overrides;

  # Resolve a package to its shared-library output when available so callers can
  # pass `pkgs.openssl` or `pkgs.libsodium` without pulling bin/perl/bash tools.
  toLibPkg = pkg: lib.getLib pkg;

  # Determine whether OCI entrypoint + cmd invokes `/bin/hako ... start`.
  cmdSubcommand =
    args:
    let
      go =
        xs:
        if xs == [ ] then
          null
        else
          let
            h = builtins.head xs;
            t = builtins.tail xs;
          in
          if h == "--config" || h == "--release-root" then
            if t == [ ] then null else go (builtins.tail t)
          else if lib.hasPrefix "-" h then
            null
          else
            h;
    in
    go args;

  normalizeRootPath =
    raw:
    let
      trimmed = lib.removeSuffix "/" raw;
    in
    if trimmed == "" then "/" else trimmed;
in
{
  name,
  tag ? "latest",
  # BEAM mode
  release ? null,
  releaseName ? null,
  releaseRoot ? "/app",
  releaseTmp ? null,
  stripReleaseShellScripts ? true,
  # Exec mode
  app ? null,
  packages ? [ ],
  appRoot ? "/app",
  config ? null,
  command ? null,
  preStart ? null,
  healthcheck ? null,
  manifestEnv ? null,
  # Shared options
  extraLibs ? [ ],
  entrypoint ? [ "/bin/hako" ],
  cmd ? [ "start" ],
  env ? [ ],
  ports ? null,
  exposedPorts ? null,
  user ? "app",
  group ? "app",
  uid ? 1001,
  gid ? 1001,
  workingDir ? null,
  labels ? { },
  maxLayers ? 100,
}:
let
  isBeam = release != null;
  hasInlineManifest =
    command != null || preStart != null || healthcheck != null || manifestEnv != null;
  hasExecInputs =
    app != null || packages != [ ] || config != null || hasInlineManifest || appRoot != "/app";
  hasBeamOnlyInputs =
    releaseName != null || releaseTmp != null || releaseRoot != "/app";

  normalizedAppRoot = normalizeRootPath appRoot;
  normalizedReleaseRoot = normalizeRootPath releaseRoot;
  effectiveRoot = if isBeam then normalizedReleaseRoot else normalizedAppRoot;
  resolvedWorkingDir = if workingDir != null then workingDir else effectiveRoot;
  resolvedPorts =
    if ports != null then
      ports
    else if isBeam then
      [ 4000 ]
    else
      [ ];
in
assert lib.assertMsg (uid != 0 && gid != 0)
  "hako mkImage requires a non-root uid and gid (got ${toString uid}:${toString gid})";
assert lib.assertMsg (!(isBeam && hasExecInputs))
  "hako mkImage: cannot combine 'release' (BEAM mode) with exec inputs (app, packages, appRoot, config, command, preStart, healthcheck, manifestEnv)";
assert lib.assertMsg (!(!isBeam && hasBeamOnlyInputs))
  "hako mkImage: releaseName, releaseTmp, and releaseRoot apply only when 'release' is provided";
assert lib.assertMsg (isBeam || app != null || packages != [ ])
  "hako mkImage: exec mode requires 'app' and/or 'packages' (or pass 'release' for BEAM mode)";
assert lib.assertMsg (isBeam || config != null || hasInlineManifest)
  "hako mkImage: exec mode requires either 'config' (path to hako.json) or inline manifest attributes (command, preStart, healthcheck, manifestEnv)";
assert lib.assertMsg (!(config != null && hasInlineManifest))
  "hako mkImage: cannot combine 'config' with inline manifest attributes (command, preStart, healthcheck, manifestEnv)";
assert lib.assertMsg (lib.hasPrefix "/" effectiveRoot && effectiveRoot != "/")
  "hako mkImage: application root must be a non-root absolute path (got ${effectiveRoot})";
let
  resolvedReleaseTmp =
    if releaseTmp != null then
      releaseTmp
    else if releaseName != null then
      "/tmp/${releaseName}"
    else
      "/tmp/hako";

  # Minimal /etc files and CA bundle.
  rootfsBase = pkgs.runCommand "hako-rootfs-base" { } ''
    mkdir -p $out/etc/ssl/certs

    cat > $out/etc/passwd <<'EOF'
    root:x:0:0:root:/root:/sbin/nologin
    ${user}:x:${toString uid}:${toString gid}:${user}:${resolvedWorkingDir}:/sbin/nologin
    EOF

    cat > $out/etc/group <<'EOF'
    root:x:0:
    ${group}:x:${toString gid}:
    EOF

    cat > $out/etc/nsswitch.conf <<'EOF'
    passwd: files
    group: files
    hosts: files dns
    networks: files
    protocols: files
    services: files
    EOF

    cp ${pkgs.cacert}/etc/ssl/certs/ca-bundle.crt $out/etc/ssl/certs/ca-certificates.crt
    ln -s ca-certificates.crt $out/etc/ssl/certs/ca-bundle.crt
    cp ${pkgs.iana-etc}/etc/services $out/etc/services
    cp ${pkgs.iana-etc}/etc/protocols $out/etc/protocols
  '';

  # Writable /tmp and /var/tmp directories (mode 1777) for non-root containers.
  tmpDirs = pkgs.runCommand "hako-tmp-dirs" { } ''
    mkdir -p $out/tmp $out/var/tmp
  '';

  # Core runtime libraries always present in the shared base layer.
  coreLibs = [
    (lib.getLib pkgs.glibc)
    (lib.getLib pkgs.stdenv.cc.cc.lib)
    (lib.getLib pkgs.ncurses)
    (lib.getLib pkgs.zlib)
  ];

  # Base runtime layer: glibc (with NSS DNS libs), libstdc++/libgcc, cacert,
  # tzdata, and minimal /etc + writable /tmp. Stable across application deploys.
  baseLayer = nix2container.buildLayer {
    copyToRoot = [
      rootfsBase
      tmpDirs
    ];
    deps = coreLibs ++ [
      pkgs.cacert
      pkgs.tzdata
      pkgs.iana-etc
    ];
    perms = [
      {
        path = tmpDirs;
        regex = ".*tmp$";
        mode = "1777";
        uid = 0;
        gid = 0;
      }
    ];
  };

  # Launcher layer: /bin/hako dynamically linked against Nix glibc.
  launcherRoot = pkgs.runCommand "hako-launcher-root" { } ''
    mkdir -p $out/bin
    cp ${launcher}/bin/hako $out/bin/hako
    chmod 0555 $out/bin/hako
  '';

  launcherLayer = nix2container.buildLayer {
    copyToRoot = [ launcherRoot ];
    layers = [ baseLayer ];
  };

  resolvedExtraLibs = map toLibPkg extraLibs;

  extraLibsLayer = nix2container.buildLayer {
    deps = resolvedExtraLibs;
    layers = [ baseLayer ];
  };

  cleanEffectiveRoot = lib.removePrefix "/" effectiveRoot;

  inlineManifestAttr =
    {
      schema_version = 1;
      runtime = "exec";
    }
    // lib.optionalAttrs (command != null) { inherit command; }
    // lib.optionalAttrs (preStart != null) { pre_start = preStart; }
    // lib.optionalAttrs (healthcheck != null) { inherit healthcheck; }
    // lib.optionalAttrs (manifestEnv != null) { env = manifestEnv; };

  execManifestSource =
    if config != null then
      config
    else
      pkgs.writeText "hako.json" (builtins.toJSON inlineManifestAttr);

  # Stage the application tree (BEAM Mix release or generic exec app/packages/manifest).
  appRootRaw =
    if isBeam then
      pkgs.runCommand "hako-app-root-raw" { } ''
        mkdir -p "$out/${cleanEffectiveRoot}"
        cp -a "${release}/." "$out/${cleanEffectiveRoot}/"
        chmod -R u+w "$out/${cleanEffectiveRoot}"
        ${lib.optionalString stripReleaseShellScripts ''
          for erts_bin in "$out/${cleanEffectiveRoot}"/erts-*/bin; do
            if [ -d "$erts_bin" ]; then
              rm -f \
                "$erts_bin/erl" "$erts_bin/erl.src" \
                "$erts_bin/start" "$erts_bin/start.src" \
                "$erts_bin/start_erl" "$erts_bin/start_erl.src"
            fi
          done
        ''}
      ''
    else
      pkgs.runCommand "hako-app-root-raw" { } ''
        dest="$out/${cleanEffectiveRoot}"
        mkdir -p "$dest"

        ${lib.optionalString (app != null) ''
          cp -a "${app}/." "$dest/"
          chmod -R u+w "$dest"
        ''}

        ${lib.concatMapStringsSep "\n" (pkg: ''
          if [ -d "${pkg}/bin" ]; then
            mkdir -p "$dest/bin"
            for entry in "${pkg}/bin"/*; do
              [ -e "$entry" ] || [ -L "$entry" ] || continue
              entry_name="$(basename "$entry")"
              link_path="$dest/bin/$entry_name"
              if [ -e "$link_path" ] || [ -L "$link_path" ]; then
                echo "ERROR: hako mkImage duplicate path ${effectiveRoot}/bin/$entry_name (conflict with package ${pkg})" >&2
                exit 1
              fi
              ln -s "$entry" "$link_path"
            done
          fi
        '') packages}

        manifest_dest="$dest/hako.json"
        if [ -e "$manifest_dest" ] || [ -L "$manifest_dest" ]; then
          echo "ERROR: hako mkImage duplicate path ${effectiveRoot}/hako.json (provided by both 'app' and manifest configuration)" >&2
          exit 1
        fi
        cp "${execManifestSource}" "$manifest_dest"
        chmod 0444 "$manifest_dest"
      '';

  extraLibPath = lib.makeLibraryPath resolvedExtraLibs;

  defaultEnv =
    if isBeam then
      [
        "RELEASE_ROOT=${normalizedReleaseRoot}"
        "RELEASE_TMP=${resolvedReleaseTmp}"
        "SSL_CERT_FILE=/etc/ssl/certs/ca-certificates.crt"
        "TZDIR=${pkgs.tzdata}/share/zoneinfo"
        "LANG=C.UTF-8"
        "LC_ALL=C.UTF-8"
        "HOME=/tmp"
      ]
      ++ lib.optional (releaseName != null) "RELEASE_NAME=${releaseName}"
      ++ lib.optional (extraLibPath != "") "LD_LIBRARY_PATH=${extraLibPath}"
    else
      [
        "HAKO_CONFIG=${normalizedAppRoot}/hako.json"
        "SSL_CERT_FILE=/etc/ssl/certs/ca-certificates.crt"
        "TZDIR=${pkgs.tzdata}/share/zoneinfo"
        "LANG=C.UTF-8"
        "LC_ALL=C.UTF-8"
        "HOME=/tmp"
      ]
      ++ lib.optional (extraLibPath != "") "LD_LIBRARY_PATH=${extraLibPath}";

  finalEnv = mergeEnv defaultEnv (normalizeEnv env);

  configRefs = pkgs.writeText "hako-image-config-refs.json" (
    builtins.toJSON {
      inherit entrypoint cmd labels;
      env = finalEnv;
    }
  );

  contentClosure = pkgs.closureInfo {
    rootPaths =
      [
        appRootRaw
        rootfsBase
        tmpDirs
        launcherRoot
        configRefs
        pkgs.cacert
        pkgs.tzdata
        pkgs.iana-etc
      ]
      ++ coreLibs
      ++ resolvedExtraLibs
      ++ packages;
  };

  contentCheckScript = ./check-content.sh;

  contentCheck = pkgs.runCommand "hako-content-check" {
    nativeBuildInputs = [ pkgs.findutils ];
  } ''
    bash "${contentCheckScript}" "${appRootRaw}" "${contentClosure}/store-paths" "${configRefs}"
    touch "$out"
  '';

  entrypointIsHako =
    entrypoint != [ ]
    && (builtins.elemAt entrypoint 0 == "/bin/hako" || builtins.elemAt entrypoint 0 == "hako");
  hakoArgs = (if entrypointIsHako then builtins.tail entrypoint else [ ]) ++ cmd;
  cmdInvokesStart = entrypointIsHako && (cmdSubcommand hakoArgs == "start");

  execRunnabilityScript = ./check-exec-runnable.sh;

  execRunnabilityCheck =
    if isBeam then
      null
    else
      pkgs.runCommand "hako-exec-runnability-check" {
        nativeBuildInputs = [
          pkgs.jq
          pkgs.binutils-unwrapped
        ];
      } ''
        bash "${execRunnabilityScript}" \
          "${launcher}/bin/hako" \
          "${appRootRaw}/${cleanEffectiveRoot}/hako.json" \
          "${appRootRaw}" \
          "${contentClosure}/store-paths" \
          "${if cmdInvokesStart then "true" else "false"}" \
          "${rootfsBase}" \
          "${launcherRoot}"
        touch "$out"
      '';

  # Gate the shipped application root on contentCheck (and execRunnabilityCheck
  # in exec mode) as build-time inputs only, without referencing them from $out
  # so OCI layer digests are unaffected.
  appRoot = pkgs.runCommand "hako-app-root" (
    {
      hakoContentCheck = contentCheck;
    }
    // lib.optionalAttrs (!isBeam) {
      hakoExecRunnabilityCheck = execRunnabilityCheck;
    }
  ) ''
    mkdir -p "$out"
    cp -a "${appRootRaw}/." "$out/"
  '';

  finalExposedPorts =
    if exposedPorts != null then
      exposedPorts
    else
      builtins.listToAttrs (
        map (p: {
          name = "${toString p}/tcp";
          value = { };
        }) resolvedPorts
      );

  packagesLayer = nix2container.buildLayer {
    deps = packages;
    layers =
      [
        baseLayer
        launcherLayer
      ]
      ++ lib.optional (resolvedExtraLibs != [ ]) extraLibsLayer;
  };

  imageLayers =
    [
      baseLayer
      launcherLayer
    ]
    ++ lib.optional (resolvedExtraLibs != [ ]) extraLibsLayer
    ++ lib.optional (packages != [ ]) packagesLayer;

  image = nix2container.buildImage {
    inherit name tag maxLayers;
    layers = imageLayers;
    copyToRoot = [ appRoot ];
    perms = [
      {
        path = appRoot;
        regex = ".*";
        uid = uid;
        gid = gid;
        uname = user;
        gname = group;
      }
    ];
    config = {
      Entrypoint = entrypoint;
      Cmd = cmd;
      User = "${toString uid}:${toString gid}";
      WorkingDir = resolvedWorkingDir;
      Env = finalEnv;
      ExposedPorts = finalExposedPorts;
    }
    // lib.optionalAttrs (labels != { }) {
      Labels = labels;
    };
  };
in
image
// {
  passthru = (image.passthru or { }) // {
    hakoChecks =
      {
        content = {
          drv = contentCheck;
          script = contentCheckScript;
          appRoot = appRootRaw;
          closureInfo = contentClosure;
          inherit configRefs;
        };
      }
      // lib.optionalAttrs (!isBeam) {
        runnability = {
          drv = execRunnabilityCheck;
          script = execRunnabilityScript;
          hakoBin = "${launcher}/bin/hako";
          manifestPath = "${appRootRaw}/${cleanEffectiveRoot}/hako.json";
          appRoot = appRootRaw;
          closureInfo = contentClosure;
          cmdInvokesStart = if cmdInvokesStart then "true" else "false";
          inherit rootfsBase launcherRoot;
        };
      };
  };
}
