defmodule Hako do
  @moduledoc """
  Mix release step for shell-less `glibc` OCI BEAM containers powered by `/bin/hako`.

  Add `{:hako, "~> 0.2", runtime: false}` to your project's dependencies and hook
  `&Hako.step/1` into your release configuration:

      def project do
        [
          releases: [
            my_app: [
              include_executables_for: [],
              steps: [:assemble, &Hako.step/1],
              hako: [
                pre_start: ["MyApp.Release.migrate()"],
                healthcheck: [path: "/health", port: 4000, timeout_ms: 3000],
                strict_shellless: true
              ]
            ]
          ]
        ]
      end

  `Hako.step/1` validates the `:hako` release options at build time and writes
  `releases/<vsn>/hako.json` (`schema_version: 1`) alongside Mix's assembled
  `.boot`, `sys.config`, `vm.args`, ERTS, and consolidated protocols. Because
  `:hako` is added with `runtime: false` and defines no OTP application, it adds
  zero runtime footprint to the built release.
  """

  alias Hako.Manifest

  @doc """
  Mix release step that validates `:hako` release options and emits
  `releases/<vsn>/hako.json`.
  """
  @spec step(Mix.Release.t()) :: Mix.Release.t()
  def step(%Mix.Release{} = release) do
    {manifest, flags} = Manifest.build(release)
    handle_executables!(release, flags)

    manifest_path = Manifest.path(release)
    File.mkdir_p!(Path.dirname(manifest_path))
    File.write!(manifest_path, Manifest.encode!(manifest))

    release
  end

  defp handle_executables!(%Mix.Release{} = release, %{
         strict_shellless: strict_shellless,
         strip_executables: strip_executables
       }) do
    executables = Keyword.get(release.options || [], :include_executables_for, [:unix])

    if executables != [] do
      if strict_shellless do
        Mix.raise(
          "Release #{inspect(release.name)} has :strict_shellless enabled in :hako, " <>
            "but :include_executables_for is #{inspect(executables)}. " <>
            "Set `include_executables_for: []` in your release configuration to avoid generating shell scripts."
        )
      end

      Mix.shell().error(
        "warning: release #{inspect(release.name)} leaves :include_executables_for set to " <>
          "#{inspect(executables)}; set `include_executables_for: []` for a shell-less Hako release."
      )

      if strip_executables do
        strip_generated_executables(release)
      end
    end
  end

  defp strip_generated_executables(%Mix.Release{path: path, name: name}) when is_binary(path) do
    app_name = to_string(name)

    for file <- [Path.join([path, "bin", app_name]), Path.join([path, "bin", "#{app_name}.bat"])] do
      if File.exists?(file) do
        File.rm!(file)
      end
    end
  end

  defp strip_generated_executables(_release), do: :ok
end
