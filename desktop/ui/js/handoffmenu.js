import { activeDevice } from './device.js';
import { menuItem, openMenu } from './dialogs.js';
import { choiceText, continueMessage, handoffChoices, handoffSignature, planChip, planWarning, warnPercent } from './handoff.js';
import { t } from './i18n.js';
import { installedKinds, now, state } from './state.js';
import { send } from './transport.js';

export const canContinue = () => !activeDevice();

export function handoffItems(agent) {
  if (!canContinue()) return [];
  return handoffChoices(agent, installedKinds(), state.usage, warnPercent(state.overview), now()).map((choice) => menuItem(choiceText(choice), () => send(continueMessage(agent, choice.kind))));
}

export function planSignature(agent) {
  return handoffSignature(agent, state.usage, warnPercent(state.overview), now());
}

export function planFlag(agent, short = false) {
  if (!canContinue()) return null;
  const warning = planWarning(agent, state.usage, warnPercent(state.overview), now());
  if (!warning) return null;
  const items = handoffItems(agent);
  if (!items.length) return planChip(warning, { short });
  return planChip(warning, {
    short,
    title: t('Continue this task in another agent'),
    onclick: (event) => {
      event.stopPropagation();
      openMenu(event.currentTarget, items, false);
    },
  });
}
