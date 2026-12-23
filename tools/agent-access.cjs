'use strict';

const { createPrivateKey, sign } = require('node:crypto');
const fs = require('node:fs');
const { Socket } = require('node:net');
const path = require('node:path');
const { isDeepStrictEqual } = require('node:util');

const owner = 'philip-roy-jones';
const repository = `${owner}/philoop`;
const repositoryId = 1494585893;
const permissions = {
    contents: 'write', pull_requests: 'write', actions: 'read', checks: 'read', statuses: 'read'
};
const grants = { ...permissions, metadata: 'read' };

function setup() {
    const query = new URLSearchParams({
        name: 'philoop-development-agent', url: `https://github.com/${repository}`,
        public: 'false', webhook_active: 'false', ...permissions
    });
    return `https://github.com/settings/apps/new?${query}
Register this private GitHub App as ${owner} and install it only on ${repository}.
Keep the app key and a trusted copy of this helper outside the agent's account and checkout.
From the owner account, pipe node agent-access.cjs <app-id> <absolute-key-path> to a trusted receiver.
Give the isolated agent only the short-lived token for GitHub CLI and HTTPS Git access.`;
}

class Refusal extends Error {}

function requireAccess(ok, message) {
    if (!ok) throw new Refusal(message);
}

function signingKey(filename) {
    requireAccess(path.isAbsolute(filename), 'Supply an absolute key path.');
    const key = fs.realpathSync(filename);
    for (let dir = path.dirname(key); ; dir = path.dirname(dir)) {
        requireAccess(!fs.existsSync(path.join(dir, '.git')), 'Keep the private key outside Git checkouts.');
        if (dir === path.dirname(dir)) break;
    }
    const file = fs.statSync(key);
    requireAccess(file.isFile() && file.nlink === 1, 'Use a standalone key file.');
    const privateKey = createPrivateKey(fs.readFileSync(key));
    requireAccess(privateKey.asymmetricKeyType === 'rsa', 'Supply a GitHub App RSA key.');
    return privateKey;
}

function jwt(id, key) {
    const now = Math.floor(Date.now() / 1000);
    const encode = value => Buffer.from(JSON.stringify(value)).toString('base64url');
    const header = encode({ alg: 'RS256', typ: 'JWT' });
    const claims = encode({ iss: id, iat: now - 60, exp: now + 300 });
    const payload = `${header}.${claims}`;
    return `${payload}.${sign('RSA-SHA256', Buffer.from(payload), key).toString('base64url')}`;
}

async function issue(id, key, request) {
    const auth = jwt(id, key);
    async function github(route, token = auth, body) {
        const response = await request(`https://api.github.com${route}`, {
            method: body ? 'POST' : 'GET', redirect: 'error', signal: AbortSignal.timeout(15000),
            headers: {
                Accept: 'application/vnd.github+json', Authorization: `Bearer ${token}`,
                'Content-Type': 'application/json', 'X-GitHub-Api-Version': '2026-03-10'
            },
            body: JSON.stringify(body)
        });
        requireAccess(response.ok, `GitHub rejected ${route} (HTTP ${response.status}).`);
        return response.json();
    }

    const app = await github('/app');
    requireAccess(app.id === id && app.owner?.login === owner
        && typeof app.slug === 'string' && /^[a-z0-9-]+$/.test(app.slug)
        && app.public !== true && isDeepStrictEqual(app.permissions, grants), 'Unexpected app or permissions.');
    const installation = await github(`/repos/${repository}/installation`);
    requireAccess(Number.isSafeInteger(installation.id) && installation.id > 0
        && installation.app_id === id && installation.app_slug === app.slug
        && installation.account?.login === owner && installation.suspended_at === null
        && installation.repository_selection === 'selected' && isDeepStrictEqual(installation.permissions, grants),
        'Unexpected installation, repository selection or permissions.');

    const access = await github(`/app/installations/${installation.id}/access_tokens`, auth,
        { repository_ids: [repositoryId], permissions: grants });
    const lifetime = Date.parse(access.expires_at) - Date.now();
    requireAccess(typeof access.token === 'string' && /^[!-~]+$/.test(access.token)
        && lifetime > 0 && lifetime <= 65 * 60 * 1000 && isDeepStrictEqual(access.permissions, grants)
        && access.repository_selection !== 'all', 'Unexpected installation token or permissions.');
    const scope = await github('/installation/repositories', access.token);
    const [repo] = scope.repositories;
    requireAccess(scope.total_count === 1 && scope.repositories.length === 1
        && repo.id === repositoryId && repo.full_name === repository, 'Token must cover only Philoop.');
    return { token: access.token, slug: app.slug, expires: new Date(access.expires_at).toISOString() };
}

function requirePipe(output) {
    requireAccess(!output.isTTY && output instanceof Socket && !output.remoteAddress,
        'Pipe stdout directly to a trusted receiver. Terminal and file output are disabled.');
}

async function main(args) {
    if (!args.length) return console.log(setup());
    const [id, filename] = args;
    requireAccess(args.length === 2 && /^[1-9]\d*$/.test(id) && Number.isSafeInteger(Number(id)),
        'Supply a numeric App ID and key path, or omit both to see setup instructions.');
    requirePipe(process.stdout);
    const access = await issue(Number(id), signingKey(filename), fetch);
    console.error(`Issued access for ${access.slug}[bot] until ${access.expires}.`);
    process.stdout.write(access.token + '\n');
}

if (require.main === module) {
    main(process.argv.slice(2)).catch(error => {
        console.error(error instanceof Refusal ? error.message : 'Could not read the app key or verify GitHub access.');
        process.exitCode = 1;
    });
}

module.exports = { issue, setup, signingKey, requirePipe };
