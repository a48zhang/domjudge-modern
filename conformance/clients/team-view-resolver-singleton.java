import java.io.ByteArrayInputStream;
import java.nio.charset.StandardCharsets;
import org.icpc.tools.contest.model.IContestObject;
import org.icpc.tools.contest.model.feed.NDJSONFeedParser;
import org.icpc.tools.contest.model.internal.Contest;

class TeamViewResolverSingleton {
  public static void main(String[] args) throws Exception {
    for (String[] frame : new String[][] {
        {"contest", "null"}, {"contest", "\"fixture\""}, {"contests", "\"fixture\""}}) {
      String type=frame[0], id=frame[1];
      String line="{\"type\":\""+type+"\",\"id\":"+id+",\"token\":\"wire-token\","
        +"\"data\":{\"id\":\"fixture\",\"name\":\"Singleton fixture\"}}\n";
      Contest contest=new Contest();
      try (NDJSONFeedParser parser=new NDJSONFeedParser()) {
        parser.parse(contest,new ByteArrayInputStream(line.getBytes(StandardCharsets.UTF_8)));
        IContestObject[] entries=contest.getObjects(IContestObject.ContestType.CONTEST);
        if (entries.length!=1 || !"fixture".equals(entries[0].getId()) || !"wire-token".equals(parser.getLastToken()))
          throw new AssertionError(type+" id="+id);
        System.out.println(type+" id="+id+": parsed one contest object and retained token");
      }
    }
  }
}
