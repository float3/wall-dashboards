import { byId, load } from "./common";

const PANELS: [string, string, string][] = [
  ["air", "Air quality", "PM, CO₂, temperature, humidity, TVOC and NOx, with an alarm"],
  ["weather", "Weather", "Now, daylight, rain timeline and the days ahead"],
  ["transit", "Departures", "Realtime departures for the configured stops"],
  ["radio", "Radio", "What plays on which output, and on what frequency"],
  ["calendar", "Calendar", "What is coming up in an iCalendar feed"],
];
load<Record<string, boolean>>("/panels")
  .then(on => {
    byId("list").innerHTML = PANELS.map(([key, name, blurb]) =>
      `<li><a class="panel ${on?.[key] ? "" : "off"}" href="/${key}">${name}
        <span>${on?.[key] ? blurb : "not configured on this host"}</span></a></li>`).join("");
  })
  .catch(() => {
    byId("list").innerHTML = "<li>service unreachable</li>";
  });
