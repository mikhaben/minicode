import { forgetTurnHeights, turnHeights } from './turnHeights';

// Defect: a chat reopened sizes its first window from a fresh guess, or a disconnected machine's
// heights outlive it while another machine's are dropped with them.
test("a session keeps its turn heights, and forgetting a machine drops only that machine's", () => {
  turnHeights('machine', 'session').set('agent:1', 40);
  turnHeights('other', 'session').set('agent:1', 72);
  expect(turnHeights('machine', 'session').get('agent:1')).toBe(40);
  forgetTurnHeights('machine');
  expect(turnHeights('machine', 'session').size).toBe(0);
  expect(turnHeights('other', 'session').get('agent:1')).toBe(72);
  forgetTurnHeights();
  expect(turnHeights('other', 'session').size).toBe(0);
});
