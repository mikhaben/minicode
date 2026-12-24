import { describeCron } from './cronText';

describe('a cron schedule in words', () => {
  it.each([
    ['30 17 24,25 12 *', 'Every year on December 24 and 25 at 17:30'],
    ['0 9 * * *', 'Every day at 09:00'],
    ['0 9 * * mon-FRI', 'Every weekday at 09:00'],
    ['0 9 * * 1,3', 'Every Monday and Wednesday at 09:00'],
    ['0 9 * * 6,7', 'Every Saturday and Sunday at 09:00'],
    ['0 9,17 * * 0', 'Every Sunday at 09:00 and 17:00'],
    ['0 9 1 * *', 'On the 1st of every month at 09:00'],
    ['0 9 11-13,22,23 * *', 'On the 11th to 13th, 22nd and 23rd of every month at 09:00'],
    ['0 0 1 JAN,jul *', 'Every year on January 1 and July 1 at 00:00'],
    ['0 9 * 6-8 1', 'Every Monday in June to August at 09:00'],
    ['0 9 * 6 *', 'Every day in June at 09:00'],
    ['* * * * *', 'Every minute'],
    ['*/15 * * * *', 'Every 15 minutes'],
    ['5 * * * *', 'Every hour at :05'],
    ['0 */2 * * *', 'Every 2 hours at :00'],
    ['0 9-17 * * 1-5', 'Every hour from 09:00 to 17:00, every weekday'],
    ['*/15 9-17 * * *', 'Every 15 minutes from 09:00 to 17:45'],
  ])('%s reads as %s', (cron, words) => {
    expect(describeCron(cron, '24h', 'en-US')).toBe(words);
  });

  it('follows the 12-hour clock', () => {
    expect(describeCron('30 17 24,25 12 *', '12h', 'en-US')).toMatch(/^Every year on December 24 and 25 at 5:30\sPM$/);
  });

  it('joins a date and a weekday the way the daemon matches them', () => {
    expect(describeCron('0 9 13 * 5', '24h')).toBe('On the 13th of every month and every Friday at 09:00');
    expect(describeCron('0 9 1-31 * 5', '24h')).toBe('Every day at 09:00');
    expect(describeCron('0 9 */2 * 1', '24h')).toBeUndefined();
  });

  it('never promises a date some months or years lack', () => {
    expect(describeCron('0 9 31 * *', '24h')).toBe('On the 31st of the month at 09:00');
    expect(describeCron('0 9 30 1,2 *', '24h')).toBe('Every year on January 30 at 09:00');
    expect(describeCron('0 9 29 2 *', '24h')).toBe('Every leap year on February 29 at 09:00');
    expect(describeCron('0 9 28,29 2 *', '24h')).toBeUndefined();
    expect(describeCron('0 9 30 2 *', '24h')).toBeUndefined();
  });

  it.each([
    '', '@daily', '0 9 * *', '0 9 * * * *', '60 * * * *', '* 24 * * *', '0 9 0 * *', '0 9 * 13 *', '0 9 * * 8', '0 9 * * monday',
    '5-1 * * * *', '*/0 * * * *', '0 9 L * *', '0 9 * * 5#2', '0 9 ? * 1', '1-2-3 * * * *', '0 9 * * sat-sun', '*/7 * * * *', '1-9 3,7 * * *',
  ])('leaves %j undescribed', cron => {
    expect(describeCron(cron, '24h')).toBeUndefined();
  });
});
