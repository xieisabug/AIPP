// Decline interactive login in background processes without passing a URL into logs.
process.stderr.write('__AIPP_ANTIGRAVITY_AUTH_URL__\n', () => process.exit(0));
