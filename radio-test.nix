# The radio service in a real user session: mpv, PipeWire and an Icecast server
# with an ICY title, all the way to the panel.
self: {
  name = "wall-radio";

  nodes.machine = {
    config,
    pkgs,
    ...
  }: {
    imports = [self.nixosModules.default];

    users.users.kiosk = {
      isNormalUser = true;
      uid = 1000;
    };

    services.pipewire = {
      enable = true;
      pulse.enable = true;
      wireplumber.enable = true;
      extraConfig.pipewire."10-sinks"."context.objects" = [
        {
          factory = "adapter";
          args = {
            "factory.name" = "support.null-audio-sink";
            "node.name" = "transmitter";
            "node.description" = "Transmitter";
            "media.class" = "Audio/Sink";
            "audio.position" = "FL,FR";
            "object.linger" = true;
          };
        }
      ];
    };

    services.icecast = {
      enable = true;
      hostname = "localhost";
      admin.password = "hackme";
      listen.port = 8000;
      extraConf = ''
        <authentication>
          <admin-user>admin</admin-user>
          <admin-password>hackme</admin-password>
          <source-password>hackme</source-password>
        </authentication>
      '';
    };
    systemd.services.tone = {
      wantedBy = ["multi-user.target"];
      after = ["icecast.service"];
      path = [pkgs.ffmpeg-headless];
      script = ''
        exec ffmpeg -re -f lavfi -i sine=frequency=440 -c:a libmp3lame -b:a 64k \
          -content_type audio/mpeg -f mp3 icecast://source:hackme@localhost:8000/tone.mp3
      '';
      serviceConfig = {
        Restart = "always";
        RestartSec = 1;
      };
    };

    services.wall-dashboards = {
      enable = true;
      radio = {
        enable = true;
        user = "kiosk";
        lookup = false;
        stations.tone = {
          url = "http://localhost:8000/tone.mp3";
          name = "Tone";
          frequency = 91.3;
          output = "transmitter";
        };
        importHomeradio = "${pkgs.writeText "config.json" (builtins.toJSON {
          streams = [
            {
              id = "old";
              name = "Old";
              url = "http://localhost:8000/nothing.mp3";
              device_name = "transmitter";
              enabled = false;
            }
          ];
          sink_frequencies.transmitter = "87.50";
        })}";
      };
    };

    environment.systemPackages = [pkgs.jq pkgs.pulseaudio];
  };

  testScript = ''
    import shlex

    api = "http://127.0.0.1:5000"
    as_kiosk = "sudo -u kiosk XDG_RUNTIME_DIR=/run/user/1000 "

    def post(path, body):
        return f"curl -fsS --json {shlex.quote(body)} {api}{path}"

    machine.wait_for_unit("icecast.service")
    machine.wait_for_unit("wall-dashboards.service")
    machine.wait_for_open_port(5000)

    with subtest("plays on the sink, inside the kiosk user's session"):
        machine.wait_until_succeeds(
            f"curl -fsS {api}/api/state | jq -e '.stations[0].runtime.status == \"playing\"'",
            timeout=120,
        )
        inputs = machine.succeed(as_kiosk + "pactl list sink-inputs")
        assert "mpv" in inputs, inputs
        state = machine.succeed(f"curl -fsS {api}/api/state")
        print(state)
        # What came out of the sink, as samples other than silence.
        heard = machine.succeed(
            "( " + as_kiosk + "timeout 3 parec -d transmitter.monitor --format=s16le || true )"
            " | tr -d '\\0' | wc -c"
        )
        print("samples heard:", heard)
        assert int(heard) > 10000, heard

    with subtest("the panel shows output, station, frequency, title and status"):
        machine.succeed(
            "curl -fsS -u admin:hackme "
            "'http://localhost:8000/admin/metadata?mount=/tone.mp3&mode=updinfo&song=A%20%3Cb%3E%20B'"
        )
        machine.wait_until_succeeds(
            "curl -fsS http://127.0.0.1:8123/radio/data | jq -e '.data.outputs[]"
            " | select(.label == \"Transmitter\") | .stations[0]"
            " | .name == \"Tone\" and .frequency == \"91.30\""
            " and .title == \"A <b> B\" and .status == \"playing\"'",
            timeout=120,
        )

    with subtest("imports homeradio's stations and outputs"):
        machine.succeed(
            f"curl -fsS {api}/api/state | jq -e '.stations[] | select(.id == \"old\")"
            " | .frequency == \"87.50\" and .enabled == false'"
        )

    with subtest("restarts mpv when it dies"):
        count = f"curl -fsS {api}/api/state | jq '.stations[0].runtime.restarts'"
        before = int(machine.succeed(count))
        machine.succeed("pkill -KILL -f '[i]nput-ipc-server'")
        machine.wait_until_succeeds(
            f"curl -fsS {api}/api/state | jq -e '.stations[0].runtime"
            f" | .restarts > {before} and .status == \"playing\"'",
            timeout=60,
        )

    with subtest("refuses other sites"):
        status = "curl -s -o /dev/null -w '%{http_code}' "
        body = '{"id": "declared:tone", "enabled": false}'
        foreign = machine.succeed(
            status + f"-H 'Origin: http://evil.example' --json '{body}' {api}/api/enable"
        )
        assert foreign == "403", foreign
        rebound = machine.succeed(status + f"-H 'Host: evil.example' {api}/api/state")
        assert rebound == "403", rebound

    with subtest("keeps what the web UI adds over a restart"):
        machine.succeed(post(
            "/api/station",
            '{"url": "http://localhost:8000/tone.mp3?2", "output": "transmitter", "enabled": true}',
        ))
        machine.succeed("systemctl --user -M kiosk@ restart wall-radio.service")
        machine.wait_until_succeeds(
            f"curl -fsS {api}/api/state | jq -e '[.stations[]"
            " | select(.enabled and .runtime.status == \"playing\")] | length == 2'",
            timeout=60,
        )

    with subtest("stops"):
        for station in ["declared:tone", "$(curl -fsS " + api + "/api/state | jq -r .stations[2].id)"]:
            machine.succeed(
                f'curl -fsS --json "{{\\"id\\": \\"{station}\\", \\"enabled\\": false}}" {api}/api/enable'
            )
        machine.fail("pgrep -f input-ipc-server")

    with subtest("the panel says when the radio service is down"):
        machine.succeed("systemctl --user -M kiosk@ stop wall-radio.service")
        machine.wait_until_succeeds(
            "curl -fsS http://127.0.0.1:8123/radio/data | jq -e '.error != null'", timeout=30
        )
  '';
}
