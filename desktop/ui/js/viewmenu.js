import { activeDevice } from './device.js';
import { ask, confirm, menuItem, openMenu } from './dialogs.js';
import { t } from './i18n.js';
import { currentFilter, currentSort, currentViews, expectSavedView } from './state.js';
import { send } from './transport.js';
import { MAX_VIEW_NAME, canMoveView, deleteMessage, moveMessage, renameMessage, saveMessage, updateMessage } from './views.js';

export const canEditViews = () => !activeDevice();

export async function saveView() {
  const [filter, sort] = [currentFilter(), currentSort()];
  const name = await ask({
    title: t('Save view'),
    text: t('Keeps this filter and sort in the sidebar and on your phone.'),
    action: t('Save'),
    placeholder: t('view name'),
    maxLength: MAX_VIEW_NAME,
  });
  if (!name) return;
  expectSavedView(name);
  send(saveMessage(name, filter, sort));
}

export function updateView(view) {
  send(updateMessage(view.id, currentFilter(), currentSort()));
}

async function renameView(view) {
  const name = await ask({ title: t('Rename the view'), value: view.name, action: t('Rename'), maxLength: MAX_VIEW_NAME });
  if (name && name !== view.name) send(renameMessage(view.id, name));
}

async function deleteView(view) {
  const sure = await confirm({ title: t('Delete the view {name}?', { name: view.name }), text: t('The agents are not touched; only the saved filter and sort go away.'), action: t('Delete'), danger: true });
  if (sure) send(deleteMessage(view.id));
}

export function viewItems(view) {
  const views = currentViews();
  return [
    menuItem(t('Rename'), () => renameView(view)),
    ...(canMoveView(views, view.id, -1) ? [menuItem(t('Move up'), () => send(moveMessage(view.id, -1)))] : []),
    ...(canMoveView(views, view.id, 1) ? [menuItem(t('Move down'), () => send(moveMessage(view.id, 1)))] : []),
    menuItem(t('Delete'), () => deleteView(view)),
  ];
}

export function openViewMenu(event, view) {
  if (!canEditViews()) return;
  event.preventDefault();
  event.stopPropagation();
  openMenu(event.currentTarget, viewItems(view), false);
}
