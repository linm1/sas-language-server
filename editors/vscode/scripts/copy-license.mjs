// Copies the LICENSE file of the repository into the extension directory, where vsce requires it.

import { copyFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const extension = resolve(dirname(fileURLToPath(import.meta.url)), '..');
copyFileSync(resolve(extension, '../../LICENSE'), join(extension, 'LICENSE'));
