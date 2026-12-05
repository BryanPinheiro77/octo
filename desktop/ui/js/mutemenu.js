import { activeDevice } from './device.js';
import { menuItem, openMenu } from './dialogs.js';
import { handoffItems } from './handoffmenu.js';
import { prItems } from './prmenu.js';
import { agentTarget, muteChoices, muteMessage, projectTarget } from './mute.js';
import { now, state } from './state.js';
import { send } from './transport.js';

const rules = () => (state.overview && Array.isArray(state.overview.mutes) ? state.overview.mutes : []);

export const canMute = () => !activeDevice();

export function muteItems(target) {
  if (!canMute()) return [];
  return muteChoices(target, rules(), now()).map((entry) => menuItem(entry.text, () => send(muteMessage(target, entry.choice, now()))));
}

export function agentMuteItems(agent) {
  return muteItems(agentTarget(agent));
}

export function projectMuteItems(project) {
  return muteItems(projectTarget(project));
}

export function openAgentMuteMenu(event, agent) {
  if (!canMute()) return;
  event.preventDefault();
  event.stopPropagation();
  openMenu(event.currentTarget, [...agentMuteItems(agent), ...handoffItems(agent), ...prItems(agent)], false);
}

export function openProjectMuteMenu(event, project) {
  if (!canMute()) return;
  event.preventDefault();
  event.stopPropagation();
  openMenu(event.currentTarget, projectMuteItems(project), false);
}
