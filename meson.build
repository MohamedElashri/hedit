project('hedit', meson_version: '>=1.3.0', default_options: ['buildtype=release'])

cargo = find_program('cargo')
python = import('python').find_installation()
source = meson.project_source_root()
build = meson.project_build_root()

release = get_option('buildtype') in ['release', 'minsize']
profile = release ? 'release' : 'debug'
features = get_option('terminal') ? [] : ['--no-default-features']
cargo_args = ['--locked', '--workspace', features]
if release
  cargo_args += ['--release']
elif get_option('debug')
  cargo_args += ['--profile', 'debugging']
  profile = 'debugging'
endif
cargo_env = {'CARGO_TARGET_DIR': build / 'cargo-target'}
if not get_option('debug')
  cargo_env += {'CARGO_INCREMENTAL': '0'}
endif

# Run from the checkout so Cargo loads the workspace's toolchain and config.
build_command = '''
from pathlib import Path
import subprocess
import sys

source, output, editor, cargo, *args = sys.argv[1:]
subprocess.run([cargo, "build", *args], cwd=source, check=True)
if sys.platform == "darwin":
    subprocess.run([sys.executable, "scripts/macos_plugin_helper.py", "--editor", editor],
                   cwd=source, check=True)
Path(output).touch()
'''
custom_target('editor',
  output: 'editor.stamp',
  command: [python, '-c', build_command, source, '@OUTPUT@',
            build / 'cargo-target' / profile / 'hedit', cargo.full_path(), cargo_args],
  build_always_stale: true, build_by_default: true, console: true, env: cargo_env,
)

test('workspace', cargo, args: ['test', '--locked', '--workspace', features],
  env: cargo_env, workdir: source, timeout: 900)
test('renderer', cargo, args: ['test', '--locked', '-p', 'egui', '-p', 'epaint', '--lib'],
  env: cargo_env, workdir: source, timeout: 900)
test('storage-tool', python, args: ['scripts/test-build-storage.py'], workdir: source)
