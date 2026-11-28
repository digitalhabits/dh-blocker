const { createHash } = require('node:crypto');
const { readFileSync } = require('node:fs');
const path = require('node:path');

// The preinstall hook runs after WebView setup and the reinstall page.
// Keep the upstream template intact except for a preflight in .onInit.
const version = '2.12.6';
const hook = 'Function .onInit\n  !insertmacro BLOCKER_EDITION_INSTALL_GUARD\n\n';
const sha256 = 'd00089d3b1a2c4a30d7b6e098079100cb8f25e980f84d4515aca4597b95e967d';
const installed = require('@tauri-apps/cli/package.json').version;
const template = readFileSync(path.join(__dirname, '../src-tauri/windows/installer.nsi'), 'utf8')
    .replace(/\r\n/g, '\n');
const upstream = template.split('\n').slice(3).join('\n').replace(hook, 'Function .onInit\n');
if (installed !== version || !template.includes(hook) ||
    createHash('sha256').update(upstream).digest('hex') !== sha256) {
    throw new Error('Review the Blocker edition preflight against the installed Tauri NSIS template.');
}
