import argparse
import json
import os
import time
import uuid
import urllib.request
import urllib.error
import datetime

CONTRACT = "resolute-device/1"

def call(url, key, message, body):
    body = dict(body, contract=CONTRACT)
    request = urllib.request.Request(url.rstrip("/") + "/device/v1/" + message,
        data=json.dumps(body).encode(), headers={"Authorization": "Device " + key,
        "Content-Type": "application/json"})
    with urllib.request.urlopen(request, timeout=15) as response:
        return json.load(response)

def main():
    parser = argparse.ArgumentParser(description="Wake an allowed agent and print its answer.")
    parser.add_argument("url")
    parser.add_argument("agent")
    parser.add_argument("--event", default="doorbell")
    parser.add_argument("--detail", default="The button was pressed.")
    parser.add_argument("--id", default=None)
    args = parser.parse_args()
    key = os.environ.get("RESOLUTE_DEVICE_KEY", "")
    if not key:
        parser.error("RESOLUTE_DEVICE_KEY must contain the device wake key")
    hello = call(args.url, key, "hello", {})
    if hello["contract"] != CONTRACT or args.agent not in hello["agents"]:
        parser.error("the door does not authorize this agent under the requested contract")
    wake = call(args.url, key, "wake", {"id": args.id or uuid.uuid4().hex,
        "agent": args.agent, "event": args.event, "detail": args.detail,
        "at": datetime.datetime.now(datetime.timezone.utc).isoformat(timespec="seconds")})
    while True:
        status = call(args.url, key, "status", {"wake_id": wake["wake_id"]})
        if status["status"] == "answered":
            print(status["answer"])
            return
        if status["status"] in ("unanswered", "refused"):
            raise RuntimeError(status.get("reason", "The wake produced no answer."))
        time.sleep(0.1)

if __name__ == "__main__":
    try:
        main()
    except urllib.error.HTTPError as error:
        raise SystemExit(error.read().decode())
