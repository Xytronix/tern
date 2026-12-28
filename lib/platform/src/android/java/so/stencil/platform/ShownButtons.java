package so.stencil.platform;

import java.util.Arrays;
import java.util.HashMap;
import java.util.Map;

/**
 * The buttons of the notification this process posted last under each id: a press
 * can arrive after a newer post took the pressed one's place, and must not take that
 * one down.
 */
final class ShownButtons {
    private final Map<String, String[]> buttons = new HashMap<>();

    /** A notification {@code id} with the buttons {@code actions} replaces the one before. */
    void posted(String id, String[] actions) {
        buttons.put(id, actions);
    }

    /** The notification {@code id} is gone. */
    void removed(String id) {
        buttons.remove(id);
    }

    /** Whether the last notification {@code id} is of this process and has the button. */
    boolean has(String id, String action) {
        String[] actions = buttons.get(id);
        return actions != null && Arrays.asList(actions).contains(action);
    }
}
