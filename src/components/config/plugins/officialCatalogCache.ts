import { version as appVersion } from '../../../../package.json';
import { officialCatalog, type OfficialPlugin } from './pluginCatalog';

const key = 'aipp.officialPlugins.v1';

export function readOfficialCatalog(): OfficialPlugin[] | undefined {
    try {
        const saved = JSON.parse(localStorage.getItem(key) ?? 'null');
        if (saved?.appVersion === appVersion) return officialCatalog.safeParse(saved.plugins).data;
    } catch { /* 缓存不可读时直接请求目录。 */ }
}

export function saveOfficialCatalog(plugins: OfficialPlugin[]) {
    try {
        localStorage.setItem(key, JSON.stringify({ appVersion, plugins }));
    } catch { /* 存储不可用时仍展示本次请求的目录。 */ }
}
