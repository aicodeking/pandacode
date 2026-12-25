// Local npm desktop commands keep Tauri's normal options and output locations.
// Official builds use build.mjs, which also signs and checks the downloads.
import { parseArgs } from 'node:util';
import { isMain, targets } from './common.mjs';
import { buildSidecars, externalBin } from './sidecars.mjs';

export async function prepareTauri(args, build = buildSidecars, platform = process.platform, arch = process.arch) {
  // Only global verbosity flags can precede a build. Stop at -- or any
  // unknown option so its value can't be mistaken for the subcommand.
  const commandIndex = args.findIndex(arg => arg !== '--verbose' && !/^-v+$/.test(arg));
  const command = args[commandIndex];
  if (!['build', 'dev', 'bundle'].includes(command)) return args;
  const flags = args.slice(commandIndex + 1);
  // Read build flags on either side of the first Cargo separator. Preserve
  // the second one so parseArgs ignores flags meant for the app itself.
  const separator = flags.indexOf('--');
  // parseArgs keeps the '=' in -t=value. Normalize only the parsing copy.
  const options = flags.filter((_, i) => i !== separator);
  const { values } = parseArgs({
    args: command === 'dev' ? options : options.map(arg => arg.replace(/^-t=/, '--target=')),
    strict: false, allowPositionals: true,
    options: {
      target: { type: 'string', short: 't' }, profile: { type: 'string' },
      debug: { type: 'boolean', short: 'd' }, release: { type: 'boolean' },
      offline: { type: 'boolean', default: false }, frozen: { type: 'boolean', default: false },
      help: { type: 'boolean', short: 'h' }, version: { type: 'boolean', short: 'V' },
    },
  });
  if (values.help || values.version) return args;
  if (command !== 'dev' && values.target === 'universal-apple-darwin') {
    throw new Error('Universal builds are not supported. Build each architecture separately (aarch64-apple-darwin and x86_64-apple-darwin).');
  }
  const useHost = values.target === undefined || (command === 'dev' && !values.target);
  const target = Object.keys(targets).find(key => useHost
    ? targets[key].platform === platform && targets[key].arch === arch
    : targets[key].triple === values.target);
  if (!target) {
    if (command === 'dev') return args;
    throw new Error(`Unsupported helper target: ${values.target ?? platform + '-' + arch}. Cannot package without helpers.`);
  }
  const debug = command === 'dev' ? !values.release : values.debug;
  const profile = values.profile ?? (debug ? 'debug' : 'release');
  await build(target, { profile, stage: true, offline: values.offline, frozen: values.frozen });
  const config = JSON.stringify({ bundle: { externalBin: externalBin(target, profile) } });
  return [...args.slice(0, commandIndex + 1), '--config', config, ...flags];
}

if (isMain(import.meta.url)) {
  const cli = await import('@tauri-apps/cli');
  try {
    await cli.run(await prepareTauri(process.argv.slice(2)), 'npm run tauri');
  } catch (error) {
    cli.logError(error.message);
    process.exitCode = 1;
  }
}
