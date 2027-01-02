// Copies LICENSE, which vsce requires, and THIRD_PARTY_NOTICES.md of the repository into the extension directory.

import { copyFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const extension = resolve(dirname(fileURLToPath(import.meta.url)), '..');
for (const file of ['LICENSE', 'THIRD_PARTY_NOTICES.md']) {
  copyFileSync(resolve(extension, '../..', file), join(extension, file));
}
