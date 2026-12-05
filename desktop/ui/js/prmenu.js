import { activeDevice } from './device.js';
import { ask, confirm, menuItem } from './dialogs.js';
import { t } from './i18n.js';
import { canOpenPr, fixMessage, hasPr, openPrMessage, prChip } from './pr.js';
import { findAgent } from './state.js';
import { toast } from './toast.js';
import { invoke, send } from './transport.js';

export const canPr = () => !activeDevice();

export function openPrPage(url) {
  invoke('open_link', { url }).catch((err) => toast(String(err), 'warn'));
}

export function openPullRequest(agent) {
  if (hasPr(agent)) return openPrPage(agent.pr.url);
  send(openPrMessage(agent));
}

export function prItems(agent) {
  if (!canPr()) return [];
  if (hasPr(agent)) return [menuItem(t('View pull request #{number}', { number: agent.pr.number }), () => openPrPage(agent.pr.url))];
  return canOpenPr(agent) ? [menuItem(t('Open pull request'), () => send(openPrMessage(agent)))] : [];
}

export function prFlag(agent, short = false) {
  return canPr() ? prChip(agent, { short, open: openPrPage }) : null;
}

export async function askPrCommit(message) {
  const agent = findAgent(message.agent);
  if (!agent) return;
  const commit = await ask({
    title: t('Commit before opening the pull request?'),
    text: t('{name} has changes that are not committed. They are committed with this message, pushed with the branch and included in the pull request.', { name: agent.name }),
    value: message.message,
    action: t('Commit and open'),
  });
  if (commit) send(openPrMessage(agent, commit));
}

export async function offerPr(message) {
  const agent = findAgent(message.agent);
  if (!agent || !agent.branch || hasPr(agent)) return;
  const sure = await confirm({
    title: t('Open a pull request for {name}?', { name: agent.name }),
    text: t('{branch} is merged here. A pull request on GitHub, with the GitHub CLI you are logged in with, shares it with your team.', { branch: agent.branch }),
    action: t('Open pull request'),
  });
  if (sure) send(openPrMessage(agent));
}

export function askToFix(agent) {
  const message = fixMessage(agent);
  if (!message) return toast(t('{name} cannot take a message now.', { name: agent.name }), 'warn');
  send(message);
  toast(t('Asked {name} to fix the checks', { name: agent.name }), 'success');
}
