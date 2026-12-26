#!/usr/bin/env node
/**
 * Run the Classroom edition in dev against a local room server.
 * DH_CLASSROOM_URL from the shell or .env wins; debug builds only accept localhost.
 */
const { spawnSync } = require('child_process');
const path = require('path');
const { loadDotenv } = require('./load-dotenv');

const repoRoot = path.join(__dirname, '..');
loadDotenv(repoRoot);
process.env.DH_CLASSROOM_URL ||= 'http://localhost:3909/classroom';
console.log(`[dev-classroom] Room server: ${process.env.DH_CLASSROOM_URL}`);

const result = spawnSync('node', [path.join(__dirname, 'run-tauri.js'), 'dev', '--config', 'src-tauri/tauri.classroom.conf.json'], {
  cwd: repoRoot,
  stdio: 'inherit',
});

process.exit(result.status === null ? 1 : result.status);
