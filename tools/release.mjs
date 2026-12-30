// Builds everything a release needs into dist/.
// Run: node tools/release.mjs   (raise the version in Cargo.toml, app/tauri.conf.json
// and android/app/build.gradle.kts first; versionCode has to grow too)
//
// Put all files from dist/ into a GitHub release tagged v<version>. Programs and phones
// in use read latest.json from the newest release and then show their Update button.
//
// Needs android/keystore.properties and, next to the keystore named there, updater.key.
// GRADLE may name another gradle than the wrapper.
import { execFileSync } from 'node:child_process';
import { cpSync, existsSync, mkdirSync, readFileSync, readdirSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';

const root = join(import.meta.dirname, '..');
const read = f => readFileSync(join(root, f), 'utf8');
const version = read('Cargo.toml').match(/^version = "(.+)"/m)[1];
const conf = JSON.parse(read('app/tauri.conf.json')).version, phone = read('android/app/build.gradle.kts').match(/versionName = "(.+)"/)[1];
if (conf !== version || phone !== version) throw Error(`the versions differ: ${version}, ${conf}, ${phone}`);
const key = join(dirname(read('android/keystore.properties').match(/^storeFile=(.+)$/m)[1].trim().replace(/\\(.)/g, '$1')), 'updater.key');
if (!existsSync(key)) throw Error('updater.key is missing: installed programs would refuse the update');

const run = (what, args, more = {}) => {
  console.log(`> ${args.join(' ')}`);
  return execFileSync(what, args, { cwd: root, stdio: ['ignore', 'ignore', 'inherit'], shell: true, maxBuffer: 1 << 28, ...more });
};
writeFileSync(join(root, 'THIRD-PARTY-NOTICES.txt'), run('node', ['tools/notices.mjs'], { stdio: ['ignore', 'pipe', 'inherit'] }));
run('cargo', ['build', '--release', '-q', '-p', 'reach-host']);
run('npx', ['--yes', '@tauri-apps/cli@2', 'build', '--config', 'installer.json'], {
  cwd: join(root, 'app'), stdio: ['ignore', 'inherit', 'pipe'],
  env: { ...process.env, TAURI_SIGNING_PRIVATE_KEY: readFileSync(key, 'utf8').trim(), TAURI_SIGNING_PRIVATE_KEY_PASSWORD: '' },
});
run(process.env.GRADLE ?? join(root, 'android/gradlew.bat'), ['--console=plain', '-q', 'testViewReleaseUnitTest', 'assembleViewRelease', 'assembleControlRelease'], { cwd: join(root, 'android') });

const dist = join(root, 'dist');
mkdirSync(dist, { recursive: true });
const setup = join(root, `target/release/bundle/nsis/Reach_${version}_x64-setup.exe`);
const apk = kind => join(root, `android/app/build/outputs/apk/${kind}/release/app-${kind}-arm64-v8a-release.apk`);
cpSync(setup, join(dist, 'Reach-setup.exe'));
cpSync(apk('view'), join(dist, 'Reach.apk'));
cpSync(apk('control'), join(dist, 'Reach-with-control.apk'));
cpSync(join(root, 'THIRD-PARTY-NOTICES.txt'), join(dist, 'THIRD-PARTY-NOTICES.txt'));
writeFileSync(join(dist, 'latest.json'), JSON.stringify({
  version,
  pub_date: new Date().toISOString(),
  platforms: {
    'windows-x86_64': {
      signature: readFileSync(setup + '.sig', 'utf8'),
      url: `https://github.com/Shimeee/Reach-PC-Remote/releases/download/v${version}/Reach-setup.exe`,
    },
  },
}, null, 2));
console.log(readdirSync(dist).join('\n'));
