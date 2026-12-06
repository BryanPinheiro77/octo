import { activeDevice } from './device.js';
import { menuItem, openMenu } from './dialogs.js';
import { clearFocusMessage, focusChoices, focusMessage, focusScope, focusTarget } from './focus.js';
import { agents, currentFilter, currentView, now, state } from './state.js';
import { send } from './transport.js';

export const canFocus = () => !activeDevice();

export const currentScope = () => (canFocus() ? focusScope(state.overview, agents(), state.usage || [], now()) : null);

export function toggleFocus(anchor) {
  if (!canFocus()) return;
  if (currentScope()) {
    send(clearFocusMessage());
    return;
  }
  const target = focusTarget(currentFilter(), currentView());
  if (!target) return;
  const items = focusChoices().map((entry) => menuItem(entry.text, () => send(focusMessage(target, entry.choice, now()))));
  openMenu(anchor, items, false);
}
