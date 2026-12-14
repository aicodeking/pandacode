// One comment in the artboard's list: its number and full text, wrapping like replies (a ds Row cuts its title to one
// line), who wrote it and where, and a "Resolved" label with muted text once resolved. Reply and Resolve/Reopen are
// separate buttons beside the pressable body, which also offers the status action to VoiceOver and TalkBack.
import { type AccessibilityActionEvent, StyleSheet, Text, View } from 'react-native';
import type { DesignComment } from '../../connect/api/design.ts';
import { Button, geometry, PressScale, type } from '../ds/index.ts';
import { useColors } from '../theme.ts';
import { commentLabel } from './geometry.ts';

const STATUS_ACTION = 'toggleStatus';
export const RESOLVED_LABEL = 'Resolved';
export const PIN_ROW_HINT = 'Shows its pin on the preview';

export interface CommentStatusAction { loading: boolean; disabled: boolean; onPress: () => void }

/** "Resolve comment 3" / "Reopen comment 3": names the comment, since the button sits apart from its text. */
export const statusActionLabel = (comment: Pick<DesignComment, 'status'> & { number: number }) =>
  `${comment.status === 'open' ? 'Resolve' : 'Reopen'} comment ${comment.number}`;

export function CommentRow({ comment, subtitle, selected, pinned = false, onPress, onReply, status }: {
  comment: DesignComment & { number: number };
  subtitle: string;
  selected: boolean;
  /** True when this comment draws a pin on the preview. */
  pinned?: boolean;
  onPress: () => void;
  onReply?: () => void;
  /** Present when this phone may resolve or reopen comments. */
  status?: CommentStatusAction;
}) {
  const colors = useColors();
  const resolved = comment.status === 'resolved';
  const ink = resolved ? colors.muted : colors.text;
  const actionLabel = statusActionLabel(comment);
  const canAct = !!status && !status.disabled && !status.loading;
  const onAction = (e: AccessibilityActionEvent) => {
    if (e.nativeEvent.actionName === STATUS_ACTION && canAct) status.onPress();
  };
  return (
    <View style={[styles.row, selected && [styles.selectedRow, { backgroundColor: colors.tintFill, borderColor: colors.tint }]]}>
      <PressScale onPress={onPress} style={styles.body} accessibilityState={{ selected }}
        accessibilityLabel={`${commentLabel(comment)}. ${subtitle}`} accessibilityHint={pinned && !resolved ? PIN_ROW_HINT : undefined}
        accessibilityActions={canAct ? [{ name: STATUS_ACTION, label: actionLabel }] : undefined} onAccessibilityAction={onAction}>
        <Text style={[type.body, { color: ink }]}>{`${comment.number}. ${comment.text}`}</Text>
        <View style={styles.meta}>
          {resolved && (
            <View style={[styles.badge, { backgroundColor: colors.cardInner, borderColor: colors.border }]}>
              <Text style={[type.caption, styles.badgeText, { color: colors.muted }]}>{RESOLVED_LABEL}</Text>
            </View>
          )}
          <Text style={[type.subhead, styles.subtitle, { color: colors.muted }]}>{subtitle}</Text>
        </View>
      </PressScale>
      {(onReply || status) && (
        <View style={styles.actions}>
          {onReply && <Button label="Reply" size="small" variant="plain" accessibilityLabel={`Reply to comment ${comment.number}`} onPress={onReply} />}
          {status && <Button label={comment.status === 'open' ? 'Resolve' : 'Reopen'} size="small" variant="raised"
            accessibilityLabel={actionLabel} loading={status.loading} disabled={status.disabled} onPress={status.onPress} />}
        </View>
      )}
    </View>
  );
}

const styles = StyleSheet.create({
  row: { flexDirection: 'row', alignItems: 'flex-start', gap: 12, paddingHorizontal: 12, paddingVertical: 6, minHeight: geometry.rowHeightSubtitle },
  // The row a tapped pin selected: an accent wash and ring, so it reads without VoiceOver.
  selectedRow: { borderRadius: geometry.innerRadius, borderCurve: 'continuous', borderWidth: StyleSheet.hairlineWidth * 2 },
  body: { flexGrow: 1, flexShrink: 1, minWidth: 0, gap: 2 },
  meta: { flexDirection: 'row', flexWrap: 'wrap', alignItems: 'center', gap: 6 },
  badge: { borderRadius: geometry.chipRadius, borderCurve: 'continuous', borderWidth: geometry.hairline, paddingHorizontal: 6, paddingVertical: 1 },
  badgeText: { fontWeight: '600' },
  subtitle: { flexShrink: 1 },
  actions: { marginTop: 2, gap: 12 },
});
