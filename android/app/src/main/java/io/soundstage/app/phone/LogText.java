package io.soundstage.app.phone;

/** Keeps repeated lines, such as an endless recursion's, from filling the log. */
final class LogText {
    private LogText() { }

    static String squash(String text) {
        StringBuilder out = new StringBuilder();
        String last = null;
        int repeats = 0;
        for (String line : text.split("\n", -1)) {
            if (line.equals(last) && !line.isEmpty()) { repeats++; continue; }
            if (repeats > 0) out.append("(").append(repeats).append(" more like this)\n");
            repeats = 0;
            out.append(line).append('\n');
            last = line;
        }
        if (repeats > 0) out.append("(").append(repeats).append(" more like this)\n");
        out.setLength(out.length() - 1);
        return out.toString();
    }

    /** Self-check: javac this file, then run it. */
    public static void main(String[] args) {
        if (!squash("a\nb\nb\nb\nc").equals("a\nb\n(2 more like this)\nc")) throw new AssertionError(squash("a\nb\nb\nb\nc"));
        if (!squash("a\na").equals("a\n(1 more like this)") || !squash("ok").equals("ok") || !squash("").isEmpty()) throw new AssertionError();
        System.out.println("LogText self-check: ok");
    }
}
