import test from 'node:test';
import assert from 'node:assert/strict';
import { isDefaultTeam, teamDefaultFooter, TEAM_DEFAULT_LABEL, TEAM_DEFAULT_NO_TEAM_TITLE } from '../src/team-mode.ts';

/** A setup as the menu holds it: the lead's model plus the team config. */
const setup = (over = {}) => ({
  architect: { provider: 'claude', model: 'sonnet', reasoningEffort: null },
  config: {
    auto: false, workers: [{ id: 'w1', name: 'Worker 1', provider: 'codex', model: 'gpt', reasoningEffort: null }],
    maxParallel: 3, maxRounds: 8, maxAssignments: 24, workspace: 'shared', summaryLimit: 3072,
    ...over,
  },
});
const library = (over = {}) => ({ enabled: true, lastSetup: setup(), activeProfileId: null, profiles: [], ...over });

test('the same setup with inheritance on is the default for new conversations', () => {
  assert.equal(isDefaultTeam(library(), setup()), true);
});

test('a differing setup, inheritance off, and no library are not the default', () => {
  assert.equal(isDefaultTeam(library(), setup({ maxParallel: 2 })), false);
  assert.equal(isDefaultTeam(library({ enabled: false }), setup()), false);
  assert.equal(isDefaultTeam(null, setup()), false);
});

test('the catalog, Council and Design Mode are ignored when comparing the default', () => {
  const withModes = setup({ council: { target: 9 }, designMode: { implement: true }, catalog: [{ provider: 'claude', model: 'sonnet' }] });
  assert.equal(isDefaultTeam(library({ lastSetup: withModes }), setup()), true);
});

test('a conversation with no default and no library is never the default', () => {
  assert.equal(isDefaultTeam(library({ lastSetup: null }), setup()), false);
  assert.equal(isDefaultTeam(library(), null), false);
});

test('the footer is checked exactly when this team is the default', () => {
  assert.deepEqual(teamDefaultFooter(library(), setup()), {
    label: TEAM_DEFAULT_LABEL, checked: true, disabled: false,
    title: 'New conversations start with this team. This conversation keeps its own.',
  });
  const off = teamDefaultFooter(library(), setup({ maxParallel: 1 }));
  assert.equal(off.checked, false);
  assert.equal(off.title, 'Turn on to start new conversations with this team. This conversation keeps its own.');
  assert.equal(teamDefaultFooter(library({ enabled: false }), setup()).checked, false);
  assert.equal(teamDefaultFooter(null, setup()).checked, false);
});

test('a conversation with no team cannot set a default and says why', () => {
  const footer = teamDefaultFooter(library(), null);
  assert.deepEqual(footer, { label: TEAM_DEFAULT_LABEL, checked: false, disabled: true, title: TEAM_DEFAULT_NO_TEAM_TITLE });
  // Even a saved default that matches nothing is never written from a teamless conversation.
  assert.equal(isDefaultTeam(library(), null), false);
});
