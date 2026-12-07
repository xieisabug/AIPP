import { sep } from 'node:path';

// OpenCode calls this hook after merging the project, user and environment configuration.
// Install workspace defaults before explicit path rules, which OpenCode evaluates last.
export default async function workspacePermissions() {
  const directories = JSON.parse(process.env.AIPP_OPENCODE_WORKSPACES || '[]');
  return {
    config(config) {
      const policy = config.permission ?? {};
      if (typeof policy === 'string' || Object.keys(policy).some(key => /[*?]/.test(key))) return;
      const external = policy.external_directory ?? {};
      if (typeof external === 'string') return;
      const defaults = {};
      for (const directory of directories) {
        const path = directory.split(sep).join('/').replace(/\/+$/, '');
        // OpenCode 1.x has no literal escape for its wildcards or POSIX backslashes.
        // Such paths can still be used under the user's normal external-directory policy.
        if (/[*?\\]/.test(path)) continue;
        const pattern = path + '/*';
        if (!Object.hasOwn(external, pattern)) defaults[pattern] = 'allow';
      }
      config.permission = { ...policy, external_directory: { ...defaults, ...external } };
    },
  };
}
