import { activeDevice } from './device.js';
import { menuItem } from './dialogs.js';
import { choiceText, continueMessage, handoffChoices } from './handoff.js';
import { agents, state } from './state.js';
import { send } from './transport.js';

export const canContinue = () => !activeDevice();

export function handoffItems(agent) {
  if (!canContinue()) return [];
  return handoffChoices(agent, state.overview, agents()).map((choice) => menuItem(choiceText(choice), () => send(continueMessage(agent, choice.kind))));
}
