"""Rules shared by the generated, source-linked ECS packages."""

load("@rules_rust//cargo:defs.bzl", "cargo_build_script")
load("@rules_rust//rust:defs.bzl", "rust_binary", "rust_library")

def _aliases(data, kind):
    return {key: alias for key, alias in data["aliases"].items() if key in data[kind]}

def _build_script(node, data, flags):
    name = node["name"]
    shared_reader = name in ["oasis7_runtime", "oasis7_world_state_control", "oasis7_world_state_effects"]
    inputs = ["Cargo.toml"]
    env = {}
    if shared_reader or name == "oasis7_proto":
        inputs.extend(["//:Cargo.lock", "//:Cargo.toml"])
        env = {
            "OASIS7_BAZEL_CARGO_LOCK": "$(execpath //:Cargo.lock)",
            "OASIS7_BAZEL_CARGO_TOML": "$(execpath :Cargo.toml)",
        }
    elif name == "oasis7_chain_live_services":
        inputs.append("//:Cargo.lock")
        env = {
            "OASIS7_BAZEL_CARGO_LOCK": "$(execpath //:Cargo.lock)",
            "OASIS7_BAZEL_TARGET_FLAGS": json.encode(flags),
        }
    elif name not in ["oasis7_world_state", "rustls"]:
        fail("declare build inputs for " + name)
    cargo_build_script(
        name = "build_script",
        pkg_name = name,
        srcs = ["build.rs"],
        crate_root = "build.rs",
        edition = node["edition"],
        version = node["version"],
        aliases = _aliases(data, "build_deps"),
        deps = data["build_deps"],
        data = inputs,
        compile_data = ["//crates/oasis7_proto:build.rs"] if shared_reader else [],
        crate_features = node["features"],
        rustc_env = {"OASIS7_BAZEL_BUILD_SCRIPT": "1"} if env else {},
        build_script_env = env,
        use_default_shell_env = False,
    )

def ecs_crate(node, data):
    """Create separate Rust actions, never a cargo build wrapper."""
    if data["deps_by_platform"] or data["build_deps_by_platform"]:
        fail("ECS expects one Linux triple")
    name = node["name"]
    flags = [
        "-Copt-level=" + node["opt"],
        "-Clto=off",
        "-Ccodegen-units=16",
        "-Cstrip=symbols",
    ]
    # These deployed consumers must never retain a builder's source path.
    # Keep the flag independent of feature unification and of developer Cargo builds.
    if name in ["oasis7_runtime_kernel", "oasis7_world_service", "oasis7_launcher_backend"]:
        flags.append("--cfg=oasis7_ecs_packaged")
    deps = data["deps"] + ["//" + path + ":lib" for path in node["local"].values()]
    aliases = _aliases(data, "deps")
    for alias, path in node["local"].items():
        aliases["//" + path + ":lib"] = alias
    if name == "oasis7_proto":
        native.exports_files(["build.rs"])
    if native.glob(["build.rs"], allow_empty = True):
        _build_script(node, data, flags)
        deps.append(":build_script")

    env = {"CARGO_PKG_NAME": name}
    if name == "oasis7_hosted_access" and node["hosted"]:
        env["OASIS7_ECS_VIEWER_MODE"] = "hosted"

    if name == "oasis7_chain_node_lifecycle":
        native.filegroup(
            name = "executable_image_sources",
            srcs = native.glob(["src/host/executable_image/**/*.rs"]),
            visibility = ["//crates/oasis7_executable_image:__pkg__"],
        )

    extra = []
    if name == "oasis7_executable_image":
        extra = ["//crates/oasis7_chain_node_lifecycle:executable_image_sources"]
    elif name == "oasis7_client_api":
        extra = ["//:config/chain-pos-defaults.env"]
    elif name == "oasis7_agent_api":
        extra = ["protocol_codegen/rust_components/ReadError.schema.json"]
    elif name == "oasis7_simulator":
        extra = native.glob(["scenarios/*.json"])

    if node["library"]:
        rust_library(
            name = "lib",
            crate_name = name.replace("-", "_"),
            srcs = native.glob(["src/**/*.rs"], exclude = ["src/bin/**"] + node["test_exclusions"]),
            compile_data = extra + native.glob(["src/**"], exclude = ["src/**/*.rs", "src/bin/**"], allow_empty = True),
            crate_root = node["library"],
            aliases = aliases,
            crate_features = node["features"],
            edition = node["edition"],
            deps = deps,
            rustc_env = env,
            rustc_flags = flags,
            version = node["version"],
            visibility = ["//visibility:public"],
        )
        deps = deps + [":lib"]
    for binary, entry in node["binaries"].items():
        rust_binary(
            name = binary,
            crate_name = binary,
            crate_root = entry,
            srcs = [entry] + native.glob([entry[:-3] + "/**/*.rs"], allow_empty = True),
            compile_data = ["//:mold_driver", "//:mold_ld"],
            aliases = aliases,
            crate_features = node["features"],
            edition = node["edition"],
            deps = deps,
            rustc_env = env,
            rustc_flags = flags + ["-Clinker=$(execpath //:mold_driver)"],
            version = node["version"],
            visibility = ["//visibility:public"],
        )
