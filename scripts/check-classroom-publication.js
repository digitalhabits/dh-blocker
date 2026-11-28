// Classroom cannot be published until the Store and historical installers
// can no longer put both editions on one device.
const manifest = require('../docs/latest-classroom-versions.json');
if (Object.keys(manifest).length !== 0) {
    throw new Error('Classroom publication is blocked. Keep its update manifest empty.');
}
