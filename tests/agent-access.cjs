'use strict';

const assert = require('node:assert/strict');
const { generateKeyPairSync, verify } = require('node:crypto');
const { Socket } = require('node:net');
const { test } = require('node:test');
const { issue, setup, signingKey, requirePipe } = require('../tools/agent-access.cjs');

const { privateKey, publicKey } = generateKeyPairSync('rsa', { modulusLength: 2048 });
const permissions = {
    contents: 'write', pull_requests: 'write', metadata: 'read',
    checks: 'read', actions: 'read', statuses: 'read'
};
const account = { login: 'philip-roy-jones' };
const repo = { id: 1494585893, full_name: 'philip-roy-jones/philoop' };

function fixture() {
    const responses = [
        { id: 17, slug: 'philoop-dev', owner: account, permissions },
        { id: 42, app_id: 17, app_slug: 'philoop-dev', account, repository_selection: 'selected',
            suspended_at: null, permissions },
        { token: 'example-installation-token', expires_at: new Date(Date.now() + 3600000).toISOString(),
            permissions, repository_selection: 'selected' },
        { total_count: 1, repositories: [repo] }
    ];
    const calls = [];
    async function request(url, options) {
        const index = calls.length;
        calls.push({ url, ...options });
        return { ok: true, status: 200, json: () => responses[index] };
    }
    return { responses, calls, run: () => issue(17, privateKey, request) };
}

test('registration is private and requests only the development permissions', () => {
    const url = new URL(setup().split('\n')[0]);
    assert.equal(url.origin + url.pathname, 'https://github.com/settings/apps/new');
    const { name, url: home, ...parameters } = Object.fromEntries(url.searchParams);
    assert.ok(name);
    assert.equal(home, 'https://github.com/' + repo.full_name);
    assert.deepEqual({ ...parameters, metadata: 'read' },
        { ...permissions, public: 'false', webhook_active: 'false' });
});

test('the key stays outside the repository and delivery requires a pipe', () => {
    assert.throws(() => signingKey('relative.pem'), /absolute/);
    assert.throws(() => signingKey(__filename), /outside Git/);
    assert.throws(() => requirePipe({ isTTY: false }), /Pipe/);
    const pipe = new Socket();
    requirePipe(pipe);
    pipe.isTTY = true;
    assert.throws(() => requirePipe(pipe), /Pipe/);
    pipe.destroy();
});

test('signs locally, requests one repository and checks the resulting token scope', async () => {
    const { run, calls, responses } = fixture();
    const result = await run();
    assert.deepEqual(result, { token: responses[2].token, slug: 'philoop-dev', expires: responses[2].expires_at });
    assert.deepEqual(calls.map(c => [c.method, c.url]), [
        ['GET', 'https://api.github.com/app'],
        ['GET', 'https://api.github.com/repos/philip-roy-jones/philoop/installation'],
        ['POST', 'https://api.github.com/app/installations/42/access_tokens'],
        ['GET', 'https://api.github.com/installation/repositories']
    ]);
    assert.ok(calls.every(c => c.redirect === 'error'));
    assert.deepEqual(JSON.parse(calls[2].body), { repository_ids: [repo.id], permissions });
    const auth = calls[0].headers.Authorization;
    assert.ok(calls.slice(0, 3).every(c => c.headers.Authorization === auth));
    const [header, claims, signature] = auth.slice('Bearer '.length).split('.');
    assert.equal(JSON.parse(Buffer.from(header, 'base64url')).alg, 'RS256');
    assert.ok(verify('RSA-SHA256', Buffer.from(header + '.' + claims), publicKey, Buffer.from(signature, 'base64url')));
    const { iss, exp, iat } = JSON.parse(Buffer.from(claims, 'base64url'));
    assert.equal(iss, 17);
    assert.ok(exp > Date.now() / 1000 && exp - iat <= 600);
    assert.equal(calls[3].headers.Authorization, 'Bearer ' + result.token);
});

test('refuses other owners, broader permissions, stale tokens and extra repositories', async () => {
    for (const [index, override] of [
        [0, { owner: { login: 'other' } }],
        [0, { permissions: { ...permissions, administration: 'write' } }],
        [1, { app_id: 18 }],
        [1, { repository_selection: 'all' }],
        [1, { suspended_at: 'yesterday' }],
        [1, { permissions: { ...permissions, workflows: 'write' } }],
        [2, { permissions: { ...permissions, statuses: 'write' } }],
        [2, { expires_at: new Date(0).toISOString() }],
        [2, { expires_at: new Date(Date.now() + 86400000).toISOString() }],
        [2, { token: 'token\nextra' }],
        [3, { total_count: 2 }],
        [3, { repositories: [{ ...repo, id: 42 }] }],
        [3, { repositories: [{ ...repo, full_name: 'other/philoop' }] }]
    ]) {
        const { run, calls, responses } = fixture();
        Object.assign(responses[index], override);
        await assert.rejects(run, /Unexpected|only Philoop/);
        assert.equal(calls.length, index + 1);
    }
});
