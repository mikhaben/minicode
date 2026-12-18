import type { StyleProp, ViewStyle } from 'react-native';
import type { ListFailure } from '@minicode/client';
import { listFailureText } from '../app/failure';
import { Button } from './Button';
import { EmptyState } from './EmptyState';
import { errorLook, type ErrorContext } from './errorLines';
import { useAnnouncement } from './useAnnouncement';

export function ErrorState({ context, error: failure, onRetry, inline = false, style }: {
  context: ErrorContext; error: string | ListFailure; onRetry?: () => void; inline?: boolean; style?: StyleProp<ViewStyle>;
}) {
  const error = typeof failure === 'string' ? failure : listFailureText(failure);
  const { icon, line } = errorLook(context, error);
  useAnnouncement(error);
  return <EmptyState testID={`error-${context}`} icon={icon} title={line} detail={error} inline={inline} style={style}>
    {onRetry ? <Button small label="Retry" onPress={onRetry} /> : null}
  </EmptyState>;
}
