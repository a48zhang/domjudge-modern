import java.awt.Robot;
import java.awt.event.InputEvent;
import java.awt.event.KeyEvent;

/** Selects the first scoring team in the pinned 1280×720 Coach View fixture. */
class CoachViewSelect {
    public static void main(String[] args) throws Exception {
        Robot robot = new Robot();
        robot.setAutoDelay(250);
        boolean desktop = args.length > 0 && args[0].equals("desktop");
        if (desktop) robot.mouseMove(520, 58);
        else robot.mouseMove(550, 31);
        robot.mousePress(InputEvent.BUTTON1_DOWN_MASK);
        robot.mouseRelease(InputEvent.BUTTON1_DOWN_MASK);
        if (desktop) return;
        for (int key : new int[] {KeyEvent.VK_HOME, KeyEvent.VK_DOWN, KeyEvent.VK_ENTER}) {
            robot.keyPress(key);
            robot.keyRelease(key);
        }
    }
}
