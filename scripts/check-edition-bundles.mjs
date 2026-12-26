import assert from 'node:assert/strict';
import { readFileSync, readdirSync } from 'node:fs';
import path from 'node:path';

const regular = 'latest-versions.json';
const classroom = 'latest-classroom-versions.json';
for (const [outDir, ownFeed, otherFeed] of [['dist', regular, classroom], ['dist-classroom', classroom, regular]]) {
    const assetDir = path.join(outDir, 'assets');
    const files = readdirSync(assetDir).filter((name) => name.endsWith('.js'));
    const scripts = files.map((file) => readFileSync(path.join(assetDir, file), 'utf8'));
    assert(scripts.some((content) => content.includes(ownFeed)), `${outDir} is missing its edition’s update feed`);
    assert(scripts.every((content) => !content.includes(otherFeed)), `${outDir} contains the opposite edition’s update feed`);
}
