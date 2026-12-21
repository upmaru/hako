{
  description = "Shell-less glibc OCI image builder, Mix release hook, and Rust PID 1 launcher for Elixir/BEAM releases";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-25.11";
    nix2container.url = "github:nlewo/nix2container";
  };

  outputs =
    {
      self,
      nixpkgs,
      nix2container,
    }:
    let
      linuxSystems = [
        "x86_64-linux"
        "aarch64-linux"
      ];
      allSystems = linuxSystems ++ [
        "x86_64-darwin"
        "aarch64-darwin"
      ];

      forSystems =
        systems: f:
        nixpkgs.lib.genAttrs systems (
          system:
          f {
            inherit system;
            pkgs = import nixpkgs { inherit system; };
          }
        );

      mkLauncher =
        pkgs:
        pkgs.rustPlatform.buildRustPackage {
          pname = "hako";
          version = "0.2.0";
          src = pkgs.lib.cleanSourceWith {
            src = ./launcher;
            filter =
              path: type:
              let
                rel = pkgs.lib.removePrefix (toString ./launcher + "/") (toString path);
              in
              !(rel == "target" || pkgs.lib.hasPrefix "target/" rel);
          };
          cargoLock.lockFile = ./launcher/Cargo.lock;

          meta = with pkgs.lib; {
            description = "Shell-less glibc PID 1 launcher and HTTP healthcheck runner for Elixir Mix releases";
            homepage = "https://github.com/upmaru/hako";
            license = licenses.asl20;
            mainProgram = "hako";
          };
        };

      mkFixtureRelease =
        pkgs:
        let
          beamPkgs = pkgs.beamMinimal27Packages;
          hakoSrc = pkgs.lib.cleanSourceWith {
            src = ./.;
            filter =
              path: type:
              let
                rel = pkgs.lib.removePrefix (toString ./. + "/") (toString path);
              in
              (rel == "mix.exs"
                || rel == "mix.lock"
                || rel == "lib"
                || pkgs.lib.hasPrefix "lib/hako" rel
                || rel == "lib/hako.ex"
                || rel == "test"
                || pkgs.lib.hasPrefix "test/fixture_app" rel)
              && !(pkgs.lib.hasPrefix "test/fixture_app/_build" rel
                || pkgs.lib.hasPrefix "test/fixture_app/deps" rel);
          };
        in
        pkgs.stdenv.mkDerivation {
          pname = "hako-fixture-release";
          version = "0.1.0";
          src = hakoSrc;

          nativeBuildInputs = [
            beamPkgs.erlang
            beamPkgs.elixir
            beamPkgs.hex
          ];

          HOME = "/tmp";
          MIX_ENV = "prod";
          HEX_OFFLINE = "1";
          LANG = "C.UTF-8";
          LC_ALL = "C.UTF-8";

          buildPhase = ''
            runHook preBuild
            export MIX_HOME="$TMPDIR/mix"
            export HEX_HOME="$TMPDIR/hex"
            export ERL_LIBS="${beamPkgs.hex}/lib/erlang/lib''${ERL_LIBS:+:$ERL_LIBS}"
            mkdir -p "$MIX_HOME" "$HEX_HOME"

            # Build the fixture app release completely offline (only local path dep :hako).
            cd test/fixture_app
            mkdir -p priv
            erts_include="$(erl -noshell -eval 'io:format("~s/erts-~s/include", [code:root_dir(), erlang:system_info(version)]), init:stop().')"
            "$CC" -shared -fPIC -O2 -I"$erts_include" c_src/sodium_probe.c -ldl -o priv/sodium_probe.so
            mix compile
            mix release
            runHook postBuild
          '';

          installPhase = ''
            runHook preInstall
            mkdir -p "$out"
            cp -a _build/prod/rel/fixture_app/. "$out/"
            runHook postInstall
          '';
        };

      mkFixtureExec =
        pkgs:
        pkgs.stdenv.mkDerivation {
          pname = "hako-fixture-exec";
          version = "0.1.0";
          src = ./test/fixture_exec;

          buildInputs = [ pkgs.openssl ];

          buildPhase = ''
            runHook preBuild
            "$CC" -O2 -Wall -Wextra pre_start.c -o fixture-exec-pre-start
            "$CC" -O2 -Wall -Wextra server.c -lssl -lcrypto -ldl -o fixture-exec-server
            runHook postBuild
          '';

          installPhase = ''
            runHook preInstall
            mkdir -p "$out/bin"
            cp fixture-exec-pre-start fixture-exec-server "$out/bin/"
            chmod 0755 "$out/bin/fixture-exec-pre-start" "$out/bin/fixture-exec-server"
            runHook postInstall
          '';
        };

      # Smoke-test applications for the runtimes the README documents as
      # supported. Their images go through the same mkImage content and
      # runnability checks as any consumer image.
      mkRuntimeBunApp =
        pkgs:
        pkgs.runCommand "hako-runtime-bun-app" { } ''
          mkdir -p "$out"
          cp ${./test/fixture_runtimes/server.js} "$out/server.js"
        '';

      mkRuntimeJvmApp =
        pkgs:
        pkgs.runCommand "hako-runtime-jvm-app" { nativeBuildInputs = [ pkgs.jdk_headless ]; } ''
          # javac requires a public class's source file to be named after it.
          cp ${./test/fixture_runtimes/Health.java} Health.java
          mkdir -p "$out/classes"
          javac --release 17 -d "$out/classes" Health.java
        '';
    in
    {
      packages = forSystems linuxSystems (
        { system, pkgs }:
        let
          launcher = mkLauncher pkgs;
          mkImage = import ./lib/mk-image.nix {
            inherit pkgs launcher;
            nix2container = nix2container.packages.${system}.nix2container;
          };
          fixture-release = mkFixtureRelease pkgs;
          fixture-exec = mkFixtureExec pkgs;
          fixture-image = mkImage {
            name = "hako-fixture";
            tag = "test";
            release = fixture-release;
            releaseName = "fixture_app";
            extraLibs = [
              pkgs.libsodium
              pkgs.openssl
            ];
            ports = [ 4000 ];
          };
          fixture-image-ci-override = mkImage {
            name = "hako-fixture";
            tag = "ci-override";
            release = fixture-release;
            releaseName = "fixture_app";
            extraLibs = [
              pkgs.libsodium
              pkgs.openssl
            ];
            ports = [ 4000 ];
            cmd = [
              "start"
              "--append-pre-start"
              "IO.puts(\"ci_extra_pre_start\")"
            ];
          };
          fixture-exec-image = mkImage {
            name = "hako-fixture-exec";
            tag = "test";
            packages = [ fixture-exec ];
            extraLibs = [
              pkgs.libsodium
              pkgs.openssl
            ];
            preStart = [ [ "/app/bin/fixture-exec-pre-start" ] ];
            command = [ "/app/bin/fixture-exec-server" ];
            healthcheck = {
              host = "127.0.0.1";
              port = 8080;
              path = "/health";
              timeout_ms = 3000;
            };
            manifestEnv = {
              FIXTURE_GREETING = "from-manifest-default";
            };
          };
          runtime-bun-image = mkImage {
            name = "hako-runtime-bun";
            tag = "test";
            app = mkRuntimeBunApp pkgs;
            packages = [ pkgs.bun ];
            command = [
              "/app/bin/bun"
              "/app/server.js"
            ];
            healthcheck = {
              port = 8080;
              path = "/health";
            };
            ports = [ 8080 ];
          };
          runtime-jvm-image = mkImage {
            name = "hako-runtime-jvm";
            tag = "test";
            app = mkRuntimeJvmApp pkgs;
            packages = [ pkgs.jre_headless ];
            command = [
              "/app/bin/java"
              "-cp"
              "/app/classes"
              "Health"
            ];
            healthcheck = {
              port = 8080;
              path = "/health";
            };
            ports = [ 8080 ];
          };
        in
        {
          inherit
            launcher
            fixture-release
            fixture-exec
            fixture-image
            fixture-image-ci-override
            fixture-exec-image
            runtime-bun-image
            runtime-jvm-image
            ;
          default = launcher;
        }
      );

      lib = forSystems linuxSystems (
        { system, pkgs }:
        {
          mkImage = import ./lib/mk-image.nix {
            inherit pkgs;
            nix2container = nix2container.packages.${system}.nix2container;
            launcher = self.packages.${system}.launcher;
          };
        }
      );

      devShells = forSystems allSystems (
        { pkgs, ... }:
        let
          beamPkgs = pkgs.beamMinimal27Packages;
        in
        {
          default = pkgs.mkShell {
            packages = [
              beamPkgs.erlang
              beamPkgs.elixir
              pkgs.rustc
              pkgs.cargo
              pkgs.git
              pkgs.jq
              pkgs.curl
              pkgs.cacert
            ];
          };
        }
      );

      checks = forSystems linuxSystems (
        { system, pkgs }:
        let
          launcher = self.packages.${system}.launcher;
          mkImage = self.lib.${system}.mkImage;
          fixtureRelease = self.packages.${system}.fixture-release;
          fixtureExec = self.packages.${system}.fixture-exec;
          fixtureImage = self.packages.${system}.fixture-image;
          fixtureImageCi = self.packages.${system}.fixture-image-ci-override;
          fixtureExecImage = self.packages.${system}.fixture-exec-image;

          customRootApp = pkgs.runCommand "hako-custom-root-app" { } ''
            mkdir -p "$out/bin" "$out/data"
            cp "${fixtureExec}/bin/fixture-exec-server" "$out/bin/server"
            chmod 0755 "$out/bin/server"
          '';

          customRootConfig = pkgs.writeText "custom-hako.json" (
            builtins.toJSON {
              schema_version = 1;
              runtime = "exec";
              command = [ "/srv/app/bin/server" ];
              healthcheck = {
                port = 8080;
                path = "/health";
              };
            }
          );

          customRootImage = mkImage {
            name = "hako-custom-root";
            tag = "test";
            app = customRootApp;
            appRoot = "/srv/app";
            workingDir = "/srv/app/data";
            config = customRootConfig;
            extraLibs = [ pkgs.openssl ];
          };

          # Static ELF binary (no PT_INTERP) built cleanly offline for either Linux arch.
          staticApp = pkgs.runCommand "hako-static-app" {
            nativeBuildInputs = [ pkgs.stdenv.cc ];
          } ''
            mkdir -p "$out/bin"
            cat > exit0.c <<'EOF'
            #if defined(__x86_64__)
            void _start(void) {
              __asm__ volatile("mov $60, %%rax; xor %%rdi, %%rdi; syscall" ::: "rax", "rdi");
            }
            #elif defined(__aarch64__)
            void _start(void) {
              __asm__ volatile("mov x8, #93; mov x0, #0; svc #0" ::: "x0", "x8");
            }
            #else
            #error "unsupported arch"
            #endif
            EOF
            "$CC" -nostdlib -static -Os exit0.c -o "$out/bin/static-exit"
            chmod 0755 "$out/bin/static-exit"
          '';

          staticExecImage = mkImage {
            name = "hako-static-exec";
            tag = "test";
            app = staticApp;
            command = [ "/app/bin/static-exit" ];
          };

          # Negative exec fixtures for Tasks 4.1 & 4.2
          dupPkgA = pkgs.runCommand "hako-dup-pkg-a" { } ''
            mkdir -p "$out/bin"
            cp "${staticApp}/bin/static-exit" "$out/bin/dup-tool"
          '';
          dupPkgB = pkgs.runCommand "hako-dup-pkg-b" { } ''
            mkdir -p "$out/bin"
            cp "${staticApp}/bin/static-exit" "$out/bin/dup-tool"
          '';
          badDupPackagesImage = mkImage {
            name = "hako-bad-dup-pkg";
            tag = "test";
            packages = [ dupPkgA dupPkgB ];
            command = [ "/app/bin/dup-tool" ];
          };

          badStartWithoutCommandImage = mkImage {
            name = "hako-bad-no-cmd";
            tag = "test";
            app = staticApp;
            healthcheck = {
              port = 8080;
              path = "/health";
            };
          };

          badMissingExeImage = mkImage {
            name = "hako-bad-missing-exe";
            tag = "test";
            app = staticApp;
            command = [ "/app/bin/does-not-exist" ];
          };

          nonExecApp = pkgs.runCommand "hako-non-exec-app" { } ''
            mkdir -p "$out/bin"
            cp "${staticApp}/bin/static-exit" "$out/bin/not-exec"
            chmod 0644 "$out/bin/not-exec"
          '';
          badNonExecImage = mkImage {
            name = "hako-bad-non-exec";
            tag = "test";
            app = nonExecApp;
            command = [ "/app/bin/not-exec" ];
          };

          missingScriptInterpApp = pkgs.runCommand "hako-bad-script-interp-app" { } ''
            mkdir -p "$out/bin"
            printf '#!/nonexistent/interp\necho hi\n' > "$out/bin/run-script"
            chmod 0755 "$out/bin/run-script"
          '';
          badScriptInterpImage = mkImage {
            name = "hako-bad-script-interp";
            tag = "test";
            app = missingScriptInterpApp;
            command = [ "/app/bin/run-script" ];
          };

          fhsInterpApp = pkgs.runCommand "hako-bad-fhs-interp-app" {
            nativeBuildInputs = [ pkgs.patchelf ];
          } ''
            mkdir -p "$out/bin"
            cp "${fixtureExec}/bin/fixture-exec-pre-start" "$out/bin/fhs-bin"
            chmod 0755 "$out/bin/fhs-bin"
            patchelf --set-interpreter /lib64/ld-linux-x86-64.so.2 "$out/bin/fhs-bin"
          '';
          badFhsInterpImage = mkImage {
            name = "hako-bad-fhs-interp";
            tag = "test";
            app = fhsInterpApp;
            command = [ "/app/bin/fhs-bin" ];
          };

          # Valid app with container-absolute directory symlink (/app/current -> /app/releases/v1)
          dirSymlinkApp = pkgs.runCommand "hako-dir-symlink-app" { } ''
            mkdir -p "$out/releases/v1/bin"
            cp "${staticApp}/bin/static-exit" "$out/releases/v1/bin/server"
            chmod 0755 "$out/releases/v1/bin/server"
            ln -s /app/releases/v1 "$out/current"
          '';
          dirSymlinkExecImage = mkImage {
            name = "hako-dir-symlink-exec";
            tag = "test";
            app = dirSymlinkApp;
            command = [ "/app/current/bin/server" ];
          };

          # Script whose executable interpreter chains to a missing runtime (#! -> #!/missing/runtime)
          chainedMissingInterpApp = pkgs.runCommand "hako-bad-chained-interp-app" { } ''
            mkdir -p "$out/bin"
            printf '#!/app/bin/interp\nrun\n' > "$out/bin/run-script"
            printf '#!/missing/runtime\nrun\n' > "$out/bin/interp"
            chmod 0755 "$out/bin/run-script" "$out/bin/interp"
          '';
          badChainedInterpImage = mkImage {
            name = "hako-bad-chained-interp";
            tag = "test";
            app = chainedMissingInterpApp;
            command = [ "/app/bin/run-script" ];
          };

          # Script whose interpreter is executable but neither ELF nor #!
          invalidInterpFormatApp = pkgs.runCommand "hako-bad-interp-format-app" { } ''
            mkdir -p "$out/bin"
            printf '#!/app/bin/not-a-real-interp\nrun\n' > "$out/bin/run-script"
            printf 'plain text not elf or shebang\n' > "$out/bin/not-a-real-interp"
            chmod 0755 "$out/bin/run-script" "$out/bin/not-a-real-interp"
          '';
          badInvalidInterpFormatImage = mkImage {
            name = "hako-bad-interp-format";
            tag = "test";
            app = invalidInterpFormatApp;
            command = [ "/app/bin/run-script" ];
          };

          # Package shipping a nested shell under share/tools/bin/sh
          pkgWithNestedShell = pkgs.runCommand "hako-pkg-nested-shell" { } ''
            mkdir -p "$out/bin" "$out/share/tools/bin"
            cp "${staticApp}/bin/static-exit" "$out/bin/server"
            chmod 0755 "$out/bin/server"
            printf '#!/bin/sh\necho nope\n' > "$out/share/tools/bin/sh"
            chmod 0755 "$out/share/tools/bin/sh"
          '';
          badNestedShellPkgImage = mkImage {
            name = "hako-bad-nested-shell";
            tag = "test";
            packages = [ pkgWithNestedShell ];
            command = [ "/app/bin/server" ];
          };

          mkExpectedRunnabilityFailureCheck =
            {
              name,
              image,
              expectedPatterns,
            }:
            let
              chk = image.passthru.hakoChecks.runnability;
            in
            pkgs.runCommand name {
              nativeBuildInputs = [
                pkgs.jq
                pkgs.binutils-unwrapped
              ];
            } ''
              set +e
              err="$(bash "${chk.script}" \
                "${chk.hakoBin}" \
                "${chk.manifestPath}" \
                "${chk.appRoot}" \
                "${chk.closureInfo}/store-paths" \
                "${chk.cmdInvokesStart}" \
                "${chk.rootfsBase}" \
                "${chk.launcherRoot}" 2>&1)"
              rc=$?
              set -e

              echo "$err"
              if [ "$rc" -eq 0 ]; then
                echo "ERROR: expected runnability check (${name}) to fail, but it succeeded" >&2
                exit 1
              fi

              ${pkgs.lib.concatMapStringsSep "\n" (pat: ''
                echo "$err" | grep -qF -- "${pat}" || {
                  echo "ERROR: expected diagnostic to contain '${pat}'" >&2
                  exit 1
                }
              '') expectedPatterns}

              touch "$out"
            '';

          dummyRelease = pkgs.runCommand "hako-dummy-release" { } ''
            mkdir -p "$out/releases/0.1.0"
            printf '15.2 0.1.0\n' > "$out/releases/start_erl.data"
          '';

          releaseWithBinSh = pkgs.runCommand "hako-bad-release-bin-sh" { } ''
            mkdir -p "$out/bin"
            cp -a "${dummyRelease}/." "$out/"
            chmod -R u+w "$out"
            printf '#!/bin/sh\necho nope\n' > "$out/bin/sh"
            chmod 0755 "$out/bin/sh"
          '';

          releaseWithShSymlink = pkgs.runCommand "hako-bad-release-sh-symlink" { } ''
            mkdir -p "$out/bin"
            cp -a "${dummyRelease}/." "$out/"
            chmod -R u+w "$out"
            ln -s /bin/hako "$out/bin/sh"
          '';

          badBashImage = mkImage {
            name = "hako-bad-bash";
            tag = "test";
            release = dummyRelease;
            releaseName = "dummy_app";
            extraLibs = [ pkgs.bash ];
          };

          badBinShImage = mkImage {
            name = "hako-bad-bin-sh";
            tag = "test";
            release = releaseWithBinSh;
            releaseName = "dummy_app";
          };

          badShSymlinkImage = mkImage {
            name = "hako-bad-sh-symlink";
            tag = "test";
            release = releaseWithShSymlink;
            releaseName = "dummy_app";
          };

          mkExpectedContentFailureCheck =
            {
              name,
              image,
              expectedPattern,
              expectedStorePattern,
            }:
            let
              chk = image.passthru.hakoChecks.content;
            in
            pkgs.runCommand name {
              nativeBuildInputs = [ pkgs.findutils ];
            } ''
              set +e
              err="$(bash "${chk.script}" "${chk.appRoot}" "${chk.closureInfo}/store-paths" "${chk.configRefs}" 2>&1)"
              rc=$?
              set -e

              echo "$err"
              if [ "$rc" -eq 0 ]; then
                echo "ERROR: expected content check (${name}) to fail, but it succeeded" >&2
                exit 1
              fi

              echo "$err" | grep -qF -- "${expectedPattern}" || {
                echo "ERROR: expected diagnostic to contain '${expectedPattern}'" >&2
                exit 1
              }

              echo "$err" | grep -qF -- "${expectedStorePattern}" || {
                echo "ERROR: expected diagnostic to name store path containing '${expectedStorePattern}'" >&2
                exit 1
              }

              touch "$out"
            '';
        in
        {
          launcher-glibc = pkgs.runCommand "hako-launcher-glibc-check" {
            nativeBuildInputs = [ pkgs.glibc.bin ];
          } ''
            ldd_out="$(ldd ${launcher}/bin/hako)"
            echo "$ldd_out"

            echo "$ldd_out" | grep -q 'libc\.so\.6' || {
              echo "ERROR: /bin/hako is not dynamically linked against glibc (libc.so.6)" >&2
              exit 1
            }

            if echo "$ldd_out" | grep -qi 'musl'; then
              echo "ERROR: /bin/hako links against musl" >&2
              exit 1
            fi

            # Every resolved shared library must come from the Nix store.
            echo "$ldd_out" | awk '/=>/ && $3 != "" { print $3 }' | while read -r libpath; do
              case "$libpath" in
                /nix/store/*) ;;
                *)
                  echo "ERROR: unexpected non-Nix library dependency: $libpath" >&2
                  exit 1
                  ;;
              esac
            done

            touch "$out"
          '';

          fixture-image-audit = pkgs.runCommand "hako-fixture-image-audit" {
            nativeBuildInputs = [ pkgs.jq pkgs.findutils pkgs.glibc.bin ];
          } ''
            img="${fixtureImage}"
            ci_img="${fixtureImageCi}"

            # 1. Verify OCI config fields
            jq -e '
              ."image-config".Entrypoint == ["/bin/hako"]
              and ."image-config".Cmd == ["start"]
              and ."image-config".User == "1001:1001"
              and ."image-config".WorkingDir == "/app"
              and (."image-config".ExposedPorts | has("4000/tcp"))
              and (."image-config".Env | any(. == "RELEASE_ROOT=/app"))
              and (."image-config".Env | any(. == "RELEASE_NAME=fixture_app"))
              and (."image-config".Env | any(. == "RELEASE_TMP=/tmp/fixture_app"))
              and (."image-config".Env | any(. == "SSL_CERT_FILE=/etc/ssl/certs/ca-certificates.crt"))
              and (."image-config".Env | any(startswith("TZDIR=")))
              and (."image-config".Env | any(startswith("LD_LIBRARY_PATH=")))
            ' "$img" >/dev/null

            # 2. Verify layer reuse between default image and CI cmd-override variant
            diff -u \
              <(jq -S '[.layers[].digest]' "$img") \
              <(jq -S '[.layers[].digest]' "$ci_img")

            # 3. Verify zero /bin/sh, bash, apk, apt, curl, musl, or nix binaries/paths in any layer
            paths="$(jq -r '.layers[] | (.paths[]?.path // empty)' "$img")"
            echo "=== OCI layer store paths ==="
            echo "$paths"

            for p in $paths; do
              base="$(basename "$p")"
              case "$base" in
                *bash*|*busybox*|*apk*|*apt*|*curl*|*musl*|*nix-2*|*lix-*)
                  echo "ERROR: forbidden package in OCI image closure: $p" >&2
                  exit 1
                  ;;
              esac
              for forbidden in bin/sh bin/bash bin/apk bin/apt bin/apt-get bin/curl bin/nix usr/bin/curl; do
                if [ -e "$p/$forbidden" ]; then
                  echo "ERROR: forbidden executable $p/$forbidden found in OCI layer" >&2
                  exit 1
                fi
              done
            done

            # 4. Verify copyTo daemonless push script exists
            test -x "${fixtureImage.copyTo}/bin/copy-to"

            # 5. Verify libsodium and glibc NSS DNS libs exist and dynamically resolve cleanly
            test -f "${pkgs.lib.getLib pkgs.glibc}/lib/libnss_dns.so.2"
            test -f "${pkgs.lib.getLib pkgs.glibc}/lib/libresolv.so.2"
            libsodium_so="$(find "${pkgs.lib.getLib pkgs.libsodium}/lib" -maxdepth 1 -name 'libsodium.so*' -type f | head -n1)"
            test -n "$libsodium_so"
            ldd "$libsodium_so" | grep -q 'libc\.so\.6'
            ! ldd "$libsodium_so" | grep -q 'not found'

            touch "$out"
          '';

          content-check-rejects-bash = mkExpectedContentFailureCheck {
            name = "hako-content-check-rejects-bash";
            image = badBashImage;
            expectedPattern = "/bin/bash";
            expectedStorePattern = "${pkgs.bash}";
          };

          content-check-rejects-bin-sh = mkExpectedContentFailureCheck {
            name = "hako-content-check-rejects-bin-sh";
            image = badBinShImage;
            expectedPattern = "/app/bin/sh";
            expectedStorePattern = "-hako-app-root-raw";
          };

          content-check-rejects-sh-symlink = mkExpectedContentFailureCheck {
            name = "hako-content-check-rejects-sh-symlink";
            image = badShSymlinkImage;
            expectedPattern = "/app/bin/sh";
            expectedStorePattern = "-hako-app-root-raw";
          };

          content-check-rejects-nested-shell = mkExpectedContentFailureCheck {
            name = "hako-content-check-rejects-nested-shell";
            image = badNestedShellPkgImage;
            expectedPattern = "/share/tools/bin/sh";
            expectedStorePattern = "-hako-pkg-nested-shell";
          };

          # Building these images runs mkImage's shell-less content check and
          # exec runnability check against pkgs.bun and pkgs.jre_headless, so a
          # nixpkgs change that adds a shell to either fails `nix flake check`.
          runtime-bun-image = self.packages.${system}.runtime-bun-image;
          runtime-jvm-image = self.packages.${system}.runtime-jvm-image;

          exec-image-audit =
            let
              conflictMix = builtins.tryEval (
                mkImage {
                  name = "bad";
                  release = dummyRelease;
                  app = staticApp;
                }
              );
              conflictConfig = builtins.tryEval (
                mkImage {
                  name = "bad";
                  app = staticApp;
                  config = customRootConfig;
                  command = [ "/app/bin/static-exit" ];
                }
              );
              missingInputs = builtins.tryEval (
                mkImage {
                  name = "bad";
                  command = [ "/app/bin/static-exit" ];
                }
              );
              missingManifest = builtins.tryEval (
                mkImage {
                  name = "bad";
                  app = staticApp;
                }
              );
              dupBuildScript = pkgs.writeText "dup-build.sh" badDupPackagesImage.passthru.hakoChecks.content.appRoot.buildCommand;
            in
            assert pkgs.lib.assertMsg (!conflictMix.success) "expected release + app to fail evaluation";
            assert pkgs.lib.assertMsg (!conflictConfig.success) "expected config + command to fail evaluation";
            assert pkgs.lib.assertMsg (!missingInputs.success) "expected missing app/packages to fail evaluation";
            assert pkgs.lib.assertMsg (!missingManifest.success) "expected missing config/inline manifest to fail evaluation";
            pkgs.runCommand "hako-exec-image-audit" {
              nativeBuildInputs = [ pkgs.jq ];
            } ''
              beam_img="${fixtureImage}"
              exec_img="${fixtureExecImage}"
              custom_img="${customRootImage}"
              static_img="${staticExecImage}"

              # 1. Verify fixture-exec-image OCI config fields
              jq -e '
                ."image-config".Entrypoint == ["/bin/hako"]
                and ."image-config".Cmd == ["start"]
                and ."image-config".User == "1001:1001"
                and ."image-config".WorkingDir == "/app"
                and ((."image-config".ExposedPorts // {}) == {})
                and (."image-config".Env | any(. == "HAKO_CONFIG=/app/hako.json"))
                and (."image-config".Env | any(. == "SSL_CERT_FILE=/etc/ssl/certs/ca-certificates.crt"))
                and (."image-config".Env | any(startswith("TZDIR=")))
                and (."image-config".Env | any(startswith("LD_LIBRARY_PATH=")))
                and (."image-config".Env | all(startswith("RELEASE_ROOT=") | not))
              ' "$exec_img" >/dev/null

              # 2. Verify lower layers (baseLayer, launcherLayer, extraLibsLayer) are shared byte-for-byte with fixture-image
              diff -u \
                <(jq -S '[.layers[0:3][].digest]' "$beam_img") \
                <(jq -S '[.layers[0:3][].digest]' "$exec_img")

              # 3. Verify custom appRoot and workingDir config
              jq -e '
                ."image-config".WorkingDir == "/srv/app/data"
                and (."image-config".Env | any(. == "HAKO_CONFIG=/srv/app/hako.json"))
              ' "$custom_img" >/dev/null

              # 4. Verify static binary and container-absolute directory-symlink images pass runnability check
              test -f "$static_img"
              test -f "${dirSymlinkExecImage}"

              # 5. Verify duplicate package paths fail staging clearly
              set +e
              dup_err="$(out="$TMPDIR/dup-out" bash "${dupBuildScript}" 2>&1)"
              dup_rc=$?
              set -e
              echo "$dup_err"
              if [ "$dup_rc" -eq 0 ]; then
                echo "ERROR: expected duplicate package path build to fail" >&2
                exit 1
              fi
              echo "$dup_err" | grep -qF "duplicate path /app/bin/dup-tool"

              touch "$out"
            '';

          exec-check-rejects-start-without-command = mkExpectedRunnabilityFailureCheck {
            name = "hako-exec-check-rejects-start-without-command";
            image = badStartWithoutCommandImage;
            expectedPatterns = [ "start" "command" ];
          };

          exec-check-rejects-missing-file = mkExpectedRunnabilityFailureCheck {
            name = "hako-exec-check-rejects-missing-file";
            image = badMissingExeImage;
            expectedPatterns = [ "/app/bin/does-not-exist" "does not exist" ];
          };

          exec-check-rejects-non-executable = mkExpectedRunnabilityFailureCheck {
            name = "hako-exec-check-rejects-non-executable";
            image = badNonExecImage;
            expectedPatterns = [ "/app/bin/not-exec" "not executable" ];
          };

          exec-check-rejects-missing-script-interp = mkExpectedRunnabilityFailureCheck {
            name = "hako-exec-check-rejects-missing-script-interp";
            image = badScriptInterpImage;
            expectedPatterns = [ "/app/bin/run-script" "/nonexistent/interp" ];
          };

          exec-check-rejects-fhs-elf-interp = mkExpectedRunnabilityFailureCheck {
            name = "hako-exec-check-rejects-fhs-elf-interp";
            image = badFhsInterpImage;
            expectedPatterns = [ "/app/bin/fhs-bin" "/lib64/ld-linux-x86-64.so.2" ];
          };

          exec-check-rejects-chained-missing-interp = mkExpectedRunnabilityFailureCheck {
            name = "hako-exec-check-rejects-chained-missing-interp";
            image = badChainedInterpImage;
            expectedPatterns = [ "/app/bin/interp" "/missing/runtime" ];
          };

          exec-check-rejects-invalid-interp-format = mkExpectedRunnabilityFailureCheck {
            name = "hako-exec-check-rejects-invalid-interp-format";
            image = badInvalidInterpFormatImage;
            expectedPatterns = [ "/app/bin/not-a-real-interp" "neither an ELF binary nor a #! script" ];
          };
        }
      );
    };
}
