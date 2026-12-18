import type { NavigationAction, Router, StackNavigationState } from '@react-navigation/native';
import type { Routes } from './types';

type Stack = StackNavigationState<Routes>;
type Opening = { name: string; params?: object };

const OPENING_ACTIONS = new Set(['PUSH', 'NAVIGATE', 'NAVIGATE_DEPRECATED']);

function opensFromCoveredScreen(state: Stack, action: NavigationAction): boolean {
  const { source } = action;
  return OPENING_ACTIONS.has(action.type) && source !== undefined && source !== state.routes[state.index]!.key && state.routes.some(route => route.key === source);
}

function sameParams(left: object | undefined, right: object | undefined): boolean {
  const a = (left ?? {}) as Record<string, unknown>, b = (right ?? {}) as Record<string, unknown>;
  const keys = Object.keys(a);
  return keys.length === Object.keys(b).length && keys.every(key => a[key] === b[key]);
}

function pushesCopyOfTop(state: Stack, action: NavigationAction): boolean {
  if (action.type !== 'PUSH') return false;
  const { name, params } = action.payload as Opening;
  const top = state.routes[state.index]!;
  return top.name === name && sameParams(top.params, params);
}

export function openOnce<Action extends NavigationAction>(original: Router<Stack, Action>): Partial<Router<Stack, Action>> {
  return {
    getStateForAction(state, action, options) {
      if (opensFromCoveredScreen(state, action) || pushesCopyOfTop(state, action)) return state;
      return original.getStateForAction(state, action, options);
    },
  };
}
