// The reply field under the selected comment's note and replies (design.reply, Control or Full), as desktop places
// it: a multiline field with the computer's byte limit, Cancel (which closes the box; the screen asks before
// discarding typed text) and a Send button locked while the reply posts, and the host's refusal in place. The screen
// owns the text, so its discard guard sees an unsent reply.
import type { ComponentRef, Ref } from 'react';
import { StyleSheet, Text, TextInput, View } from 'react-native';
import { MAX_COMMENT_BYTES, replyLimit } from '../../connect/api/design.ts';
import { Button, geometry, type } from '../ds/index.ts';
import { useColors } from '../theme.ts';

export function ReplyBox({ inputRef, number, value, onChange, onSend, onCancel, pending, disabled, error }: {
  inputRef: Ref<ComponentRef<typeof TextInput>>;
  number: number;
  value: string;
  onChange: (text: string) => void;
  onSend: () => void;
  /** Closes the box; the screen keeps the draft unless the user discards it. */
  onCancel: () => void;
  /** This reply is posting: the field and button lock until it lands or fails. */
  pending: boolean;
  /** Another write is running, or the comments aren't current enough to reply to. */
  disabled: boolean;
  error: string;
}) {
  const colors = useColors();
  // Hidden characters never reach the host, so they don't count toward its limit either; the send path checks the same text.
  const { body, limit } = replyLimit(value);
  return (
    <View style={styles.box}>
      <TextInput ref={inputRef} autoFocus value={value} onChangeText={onChange} multiline maxLength={MAX_COMMENT_BYTES} placeholder="Reply"
        placeholderTextColor={colors.faint} accessibilityLabel={`Reply to comment ${number}`} editable={!pending}
        style={[type.body, styles.input, { color: colors.text, backgroundColor: colors.cardInner, borderColor: colors.borderInner }]} />
      {limit.hint && <Text accessibilityLiveRegion="polite" style={[type.footnote, { color: limit.over ? colors.danger : colors.muted }]}>{limit.hint}</Text>}
      {!!error && <Text accessibilityLiveRegion="polite" style={[type.footnote, { color: colors.danger }]}>{error}</Text>}
      <View style={styles.actions}>
        <Button label="Cancel" size="small" variant="plain" accessibilityLabel={`Cancel reply to comment ${number}`} disabled={pending} onPress={onCancel} />
        <Button label={pending ? 'Sending…' : 'Reply'} size="small" variant="primary" loading={pending}
          accessibilityLabel={`Send reply to comment ${number}`} disabled={disabled || !body || limit.over} onPress={onSend} />
      </View>
    </View>
  );
}

const styles = StyleSheet.create({
  box: { paddingHorizontal: geometry.rowInset * 2, paddingBottom: geometry.sectionGap, gap: 6 },
  input: { minHeight: 56, paddingHorizontal: geometry.sectionGap, paddingVertical: geometry.sectionGap, borderRadius: geometry.innerRadius, borderCurve: 'continuous', borderWidth: geometry.hairline, textAlignVertical: 'top' },
  actions: { flexDirection: 'row', justifyContent: 'flex-end', gap: 8 },
});
