#!/usr/bin/env bash
# Launches a 6529 AI instance in an AWS account, with the AWS CLI. It
# creates, or finds by its tags, everything the instance needs:
#   - a VPC with one public subnet per zone, for outbound traffic;
#   - a security group with no inbound rules;
#   - when the config turns [network] on, a second security group that
#     lets TCP and UDP port 4529 in from NETWORK_CIDR, and Kubo's port,
#     4001 unless the config sets swarm_port, when the IPFS offer is on;
#   - an instance role that lets SSM Session Manager reach the instance;
# then starts one instance whose startup script runs bootstrap.sh, or
# bootstrap-mac.sh on an EC2 Mac.
#
#   AWS_PROFILE=PROFILE BUCKET=name deploy/aws/launch.sh            # on-demand
#   AWS_PROFILE=PROFILE BUCKET=name MARKET=spot MAX_MINUTES=120 deploy/aws/launch.sh
#
# The instance builds 6529-ai from this repository's committed source: the
# script packs HEAD with git archive, puts it in BUCKET (a private bucket in
# the same account), and gives the instance a link that expires in 12 hours.
#
# These variables go to the instance, and run-config.py writes them into
# the config it runs, so none of them is committed:
#   PROVIDERS          the providers to use, space-separated contact
#                      multiaddrs, /p2p/<peer ID> optional
#   NETWORK_NAME       the network's name, over the config's
#   ANNOUNCE           the addresses others reach the instance at; left
#                      out, its public and private IPv4 addresses
#   REGISTRY_INDEX     the registry index's CID
#   REGISTRY_GATEWAYS  IPFS gateways, REGISTRY_PEERS Kubo's peers
#   REGISTRY_SERVE     registry models to serve, space-separated
#   TEST_WALLET        0 leaves the instance's serving key unlinked; else
#                      it links it to a test account of its own
# NETWORK_CIDR is the range the network port lets in, space-separated
# CIDRs: the VPC's range unless set.
#
# An instance on Linux shuts itself down, and so terminates, MAX_MINUTES
# after it boots (24 hours unless set), even if no one is watching it. An
# EC2 Mac (TYPE mac-*) runs on a dedicated host, HOST_ID, that AWS bills
# for at least 24 hours; it stops after MAX_MINUTES, and the host stays
# until you release it (deploy/aws/README.md).
#
# The first security group lets no connection in, and no SSH key is made.
# The API listens on loopback only. With the IPFS offer on, Kubo listens
# on port 4001 on every address. With [network] on too, the second group
# lets Kubo's port in from NETWORK_CIDR, so other providers' Kubo fetch
# registry files from it; otherwise a peer reaches Kubo only over a
# connection Kubo opened. Reach the instance with SSM (deploy/aws/README.md).
#
# Starting the instance costs money from the moment it runs: AWS's list
# price for p5en.48xlarge was $63.30 an hour on demand on 12 November 2026.
set -euo pipefail
# Git Bash on Windows rewrites arguments that start with "/", such as SSM
# parameter names; this stops it. Elsewhere it does nothing.
export MSYS_NO_PATHCONV=1

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
# Native programs on Windows (git, the AWS CLI) need a Windows path.
REPO_NATIVE="$REPO"
command -v cygpath >/dev/null && REPO_NATIVE=$(cygpath -m "$REPO")
REGION="${AWS_REGION:-${AWS_DEFAULT_REGION:-$(command aws configure get region || true)}}"
[ -n "$REGION" ] || { echo "set AWS_REGION, or a region in the AWS profile" >&2; exit 1; }
TYPE="${TYPE:-p5en.48xlarge}"
AZ="${AZ:-}"
MARKET="${MARKET:-on-demand}"
MAX_MINUTES="${MAX_MINUTES:-1440}"
ROOT_GB="${ROOT_GB:-300}"
# For a CPU-only test: GPU=none, CONFIG=deploy/aws/cpu-test.toml, a CPU TYPE,
# and the plain Ubuntu image.
GPU="${GPU:-cuda}"
# An EC2 Mac (mac-m4pro.metal and the other mac* types) runs macOS, and
# bootstrap-mac.sh builds the engines with Metal there.
OS=linux
DEFAULT_CONFIG=deploy/aws/6529-ai.toml
case "$TYPE" in mac*) OS=macos DEFAULT_CONFIG=deploy/aws/mac-test.toml ;; esac
CONFIG="${CONFIG:-$DEFAULT_CONFIG}"
AMI_PARAM="${AMI_PARAM:-/aws/service/deeplearning/ami/x86_64/base-oss-nvidia-driver-gpu-ubuntu-24.04/latest/ami-id}"
if [ "$GPU" = none ] && [ "$OS" = linux ]; then
  # Ubuntu's image for the type's processor: arm64 for Graviton.
  CPU_ARCH=$(command aws --region "$REGION" --output text ec2 describe-instance-types --instance-types "$TYPE" \
    --query 'InstanceTypes[0].ProcessorInfo.SupportedArchitectures[0]')
  case "$CPU_ARCH" in arm64) UBUNTU_ARCH=arm64 ;; *) UBUNTU_ARCH=amd64 ;; esac
  AMI_PARAM="${AMI_PARAM_CPU:-/aws/service/canonical/ubuntu/server/24.04/stable/current/$UBUNTU_ARCH/hvm/ebs-gp3/ami-id}"
fi
[ "$OS" = macos ] && AMI_PARAM="${AMI_PARAM_MAC:-/aws/service/ec2-macos/sequoia/arm64_mac/latest/image_id}"
NAME="6529-ai-demo"
BUCKET="${BUCKET:?set BUCKET to a private S3 bucket in the same account}"
TAG="Key=project,Value=6529-ai"
aws() { command aws --region "$REGION" --output text "$@"; }
log() { printf '%s  %s\n' "$(date -u +%H:%M:%S)" "$*"; }
die() { printf 'error: %s\n' "$*" >&2; exit 1; }

# --- The launch-time variables, checked before anything is made. ---------------
CONFIG_PATH="$CONFIG"
case "$CONFIG_PATH" in /*) ;; *) CONFIG_PATH="$REPO/$CONFIG_PATH" ;; esac
[ -f "$CONFIG_PATH" ] || die "no config at $CONFIG"
# Whether the config turns [network] on, and the IPFS offer with Kubo's
# port for other IPFS peers.
NETWORK=$(awk '/^\[/ {t = $0} t == "[network]" && /^enabled[[:space:]]*=[[:space:]]*true/ {print "on"}' "$CONFIG_PATH")
IPFS=$(awk '/^\[/ {t = $0} t == "[offers.ipfs]" && /^enabled[[:space:]]*=[[:space:]]*true/ {print "on"}' "$CONFIG_PATH")
KUBO_PORT=$(awk '/^\[/ {t = $0} t == "[offers.ipfs]" && /^swarm_port[[:space:]]*=/ {gsub(/[^0-9]/, ""); print}' "$CONFIG_PATH")
KUBO_PORT="${KUBO_PORT:-4001}"
for a in ${REGISTRY_PEERS:-}; do
  [[ $a =~ ^/[A-Za-z0-9./:_-]+/p2p/[1-9A-HJ-NP-Za-km-z]+$ ]] || die "$a is not a multiaddr that ends in /p2p/<peer ID>"
done
for a in ${PROVIDERS:-} ${ANNOUNCE:-}; do [[ $a =~ ^/[A-Za-z0-9./:_-]+$ ]] || die "$a is not a multiaddr"; done
[ -z "${REGISTRY_INDEX:-}" ] || [[ $REGISTRY_INDEX =~ ^b[a-z2-7]+$ ]] || die "REGISTRY_INDEX $REGISTRY_INDEX is not a CID"
for m in ${REGISTRY_SERVE:-}; do [[ $m =~ ^[A-Za-z0-9._:@-]+$ ]] || die "$m is not a registry model's name"; done
[ -z "${NETWORK_NAME:-}" ] || [[ $NETWORK_NAME =~ ^[a-z0-9.-]+$ ]] || die "NETWORK_NAME $NETWORK_NAME: lowercase letters, digits, - and ."
if [ -n "${PROVIDERS:-}${ANNOUNCE:-}${NETWORK_NAME:-}" ] && [ "$NETWORK" != on ]; then
  die "$CONFIG does not turn [network] on, so PROVIDERS, ANNOUNCE and NETWORK_NAME do nothing"
fi
if [ "$OS" = macos ]; then
  [ -n "${HOST_ID:-}" ] || die "an EC2 Mac runs on a dedicated host: allocate one (deploy/aws/README.md) and set HOST_ID"
  [ "$MARKET" = on-demand ] || die "an EC2 Mac has no spot market"
  AZ=$(aws ec2 describe-hosts --host-ids "$HOST_ID" --query 'Hosts[0].AvailabilityZone')
fi

# --- Zone: the first one that offers the instance type. ----------------------
if [ -z "$AZ" ]; then
  AZ=$(aws ec2 describe-instance-type-offerings --location-type availability-zone \
    --filters "Name=instance-type,Values=$TYPE" --query 'InstanceTypeOfferings[0].Location')
  [ "$AZ" != None ] || { echo "no zone in $REGION offers $TYPE" >&2; exit 1; }
fi
if [ "$OS" = macos ]; then
  log "$TYPE on host $HOST_ID in $AZ, stops after $MAX_MINUTES minutes"
else
  log "$TYPE in $AZ, $MARKET, terminates after $MAX_MINUTES minutes"
fi

# --- Network. ------------------------------------------------------------------
# The VPC stays out of 10.65.0.0/16, the range 6529-ai tries first for
# its VM sessions, so the test runs on the usual addresses. (On a network
# that takes it, 6529-ai moves sessions to the next free range.)
VPC_CIDR="${VPC_CIDR:-10.80.0.0/16}"
VPC_PREFIX="${VPC_CIDR%.*.*}"
VPC=$(aws ec2 describe-vpcs --filters "Name=tag:Name,Values=$NAME" "Name=cidr-block,Values=$VPC_CIDR" --query 'Vpcs[0].VpcId')
if [ "$VPC" = None ]; then
  VPC=$(aws ec2 create-vpc --cidr-block "$VPC_CIDR" --query Vpc.VpcId \
    --tag-specifications "ResourceType=vpc,Tags=[{Key=Name,Value=$NAME},{$TAG}]")
  aws ec2 modify-vpc-attribute --vpc-id "$VPC" --enable-dns-hostnames
  IGW=$(aws ec2 create-internet-gateway --query InternetGateway.InternetGatewayId \
    --tag-specifications "ResourceType=internet-gateway,Tags=[{Key=Name,Value=$NAME},{$TAG}]")
  aws ec2 attach-internet-gateway --vpc-id "$VPC" --internet-gateway-id "$IGW"
  RT=$(aws ec2 describe-route-tables --filters "Name=vpc-id,Values=$VPC" --query 'RouteTables[0].RouteTableId')
  aws ec2 create-route --route-table-id "$RT" --destination-cidr-block 0.0.0.0/0 --gateway-id "$IGW" >/dev/null
  log "made VPC $VPC"
fi
SUBNET=$(aws ec2 describe-subnets --filters "Name=vpc-id,Values=$VPC" "Name=availability-zone,Values=$AZ" \
  --query 'Subnets[0].SubnetId')
if [ "$SUBNET" = None ]; then
  n=$(aws ec2 describe-subnets --filters "Name=vpc-id,Values=$VPC" --query 'length(Subnets)')
  SUBNET=$(aws ec2 create-subnet --vpc-id "$VPC" --availability-zone "$AZ" --cidr-block "$VPC_PREFIX.$n.0/24" \
    --query Subnet.SubnetId --tag-specifications "ResourceType=subnet,Tags=[{Key=Name,Value=$NAME},{$TAG}]")
  aws ec2 modify-subnet-attribute --subnet-id "$SUBNET" --map-public-ip-on-launch
  log "made subnet $SUBNET"
fi
SG=$(aws ec2 describe-security-groups --filters "Name=vpc-id,Values=$VPC" "Name=group-name,Values=$NAME" \
  --query 'SecurityGroups[0].GroupId')
if [ "$SG" = None ]; then
  SG=$(aws ec2 create-security-group --vpc-id "$VPC" --group-name "$NAME" \
    --description "6529 AI demo: no inbound traffic" --query GroupId \
    --tag-specifications "ResourceType=security-group,Tags=[{Key=Name,Value=$NAME},{$TAG}]")
  log "made security group $SG, with no inbound rules"
fi
# The network's port, only for an instance whose config turns [network]
# on: TCP for yamux over Noise, UDP for QUIC. With the IPFS offer on too,
# Kubo's port as well: a provider's document gives its Kubo's address,
# and the others' Kubo dial it for the registry files it holds.
SGS=("$SG")
if [ "$NETWORK" = on ]; then
  NETWORK_CIDR="${NETWORK_CIDR:-$VPC_CIDR}"
  for cidr in $NETWORK_CIDR; do
    [[ $cidr =~ ^[0-9]{1,3}(\.[0-9]{1,3}){3}/[0-9]{1,2}$ ]] || die "NETWORK_CIDR: $cidr is not an IPv4 CIDR"
  done
  [[ $KUBO_PORT =~ ^[0-9]{1,5}$ ]] || die "swarm_port $KUBO_PORT in $CONFIG is not a port"
  NET_SG=$(aws ec2 describe-security-groups --filters "Name=vpc-id,Values=$VPC" "Name=group-name,Values=$NAME-network" \
    --query 'SecurityGroups[0].GroupId')
  if [ "$NET_SG" = None ]; then
    NET_SG=$(aws ec2 create-security-group --vpc-id "$VPC" --group-name "$NAME-network" \
      --description "6529 AI network: TCP and UDP port 4529, and the Kubo port with IPFS on" --query GroupId \
      --tag-specifications "ResourceType=security-group,Tags=[{Key=Name,Value=$NAME-network},{$TAG}]")
    log "made security group $NET_SG for the network's port"
  fi
  ports=("4529:6529-ai-network")
  if [ "$IPFS" = on ]; then
    ports+=("$KUBO_PORT:6529-ai-kubo")
  fi
  for cidr in $NETWORK_CIDR; do
    for p in "${ports[@]}"; do
      for proto in tcp udp; do
        rule="IpProtocol=$proto,FromPort=${p%%:*},ToPort=${p%%:*},IpRanges=[{CidrIp=$cidr,Description=${p#*:}}]"
        if ! out=$(aws ec2 authorize-security-group-ingress --group-id "$NET_SG" --ip-permissions "$rule" 2>&1); then
          grep -q InvalidPermission.Duplicate <<<"$out" || die "opening port ${p%%:*}/$proto to $cidr: $out"
        fi
      done
    done
  done
  if [ "$IPFS" = on ]; then
    log "the network's port 4529 and Kubo's port $KUBO_PORT, TCP and UDP, are open to $NETWORK_CIDR"
  else
    log "the network's port 4529, TCP and UDP, is open to $NETWORK_CIDR"
  fi
  SGS+=("$NET_SG")
fi

# --- Instance role for SSM. ------------------------------------------------------
if ! aws iam get-role --role-name "$NAME" >/dev/null 2>&1; then
  aws iam create-role --role-name "$NAME" --tags "$TAG" >/dev/null --assume-role-policy-document \
    '{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":"ec2.amazonaws.com"},"Action":"sts:AssumeRole"}]}'  # scrub-check: allow(cloud-host): an IAM service principal, not a host
  aws iam attach-role-policy --role-name "$NAME" --policy-arn arn:aws:iam::aws:policy/AmazonSSMManagedInstanceCore
  aws iam create-instance-profile --instance-profile-name "$NAME" >/dev/null
  aws iam add-role-to-instance-profile --instance-profile-name "$NAME" --role-name "$NAME"
  log "made instance role $NAME; waiting for it to reach EC2"
  sleep 15
fi

# --- Image: AWS's Deep Learning Base GPU AMI, Ubuntu 24.04, or macOS. -------------
AMI=$(aws ssm get-parameter --query Parameter.Value --name "$AMI_PARAM")
ROOT_DEVICE=$(aws ec2 describe-images --image-ids "$AMI" --query 'Images[0].RootDeviceName')
log "image $AMI, root device $ROOT_DEVICE"

# --- Startup script: fetch this repository's source, then run bootstrap.sh. -------
COMMIT=$(git -C "$REPO_NATIVE" rev-parse --short=12 HEAD)
SRC=$(mktemp)
USERDATA=$(mktemp)
trap 'rm -f "$SRC" "$USERDATA"' EXIT
SRC_PATH="$SRC"
command -v cygpath >/dev/null && SRC_PATH=$(cygpath -m "$SRC")  # native programs need a Windows path there
git -C "$REPO_NATIVE" archive --format=tar.gz -o "$SRC_PATH" HEAD
# The link is signed for the bucket's own region, which can differ from the
# instance's.
BUCKET_REGION=$(command aws --region "$REGION" s3api head-bucket --bucket "$BUCKET" --query BucketRegion --output text)
command aws --region "$BUCKET_REGION" s3 cp --only-show-errors "$SRC_PATH" "s3://$BUCKET/source/6529-ai-$COMMIT.tar.gz"
SOURCE_URL=$(command aws --region "$BUCKET_REGION" s3 presign "s3://$BUCKET/source/6529-ai-$COMMIT.tar.gz" --expires-in 43200)
log "source $COMMIT uploaded"
# The variables for bootstrap.sh, each quoted for the shell that reads them.
VARS=""
for v in GPU CONFIG PROVIDERS NETWORK_NAME ANNOUNCE REGISTRY_INDEX REGISTRY_GATEWAYS REGISTRY_PEERS REGISTRY_SERVE TEST_WALLET; do
  [ -z "${!v:-}" ] || VARS+="$v=$(printf %q "${!v}") "
done
SCRIPT=bootstrap.sh
RUN="$VARS nohup /opt/6529-ai-repo/deploy/aws/$SCRIPT </dev/null >/var/log/6529-ai-bootstrap.log 2>&1 &"
if [ "$OS" = macos ]; then
  SCRIPT=bootstrap-mac.sh
  # macOS's nohup exits with "can't detach from console" when the startup
  # script has no terminal, so the script never starts; a subshell puts it
  # in the background instead.
  RUN="( $VARS /opt/6529-ai-repo/deploy/aws/$SCRIPT </dev/null >/var/log/6529-ai-bootstrap.log 2>&1 & )"
fi
cat >"$USERDATA" <<EOF
#!/bin/bash
set -euo pipefail
shutdown -h +$MAX_MINUTES "6529 AI: time limit reached"
mkdir -p /opt/6529-ai-repo
curl -fsSL --retry 5 '$SOURCE_URL' | tar -xz -C /opt/6529-ai-repo
$RUN
EOF
size=$(wc -c <"$USERDATA")
[ "$size" -le 16384 ] || { echo "startup script is $size bytes; EC2 allows 16384" >&2; exit 1; }
USERDATA_PATH="$USERDATA"
command -v cygpath >/dev/null && USERDATA_PATH=$(cygpath -m "$USERDATA")  # the CLI is a Windows program there

OPTS=()
[ "$MARKET" = spot ] && OPTS+=(--instance-market-options 'MarketType=spot,SpotOptions={SpotInstanceType=one-time,InstanceInterruptionBehavior=terminate}')
# A Mac runs on its dedicated host and stops at the time limit; a Linux
# instance terminates.
if [ "$OS" = macos ]; then
  OPTS+=(--placement "HostId=$HOST_ID")
else
  OPTS+=(--instance-initiated-shutdown-behavior terminate)
fi

ID=$(aws ec2 run-instances --image-id "$AMI" --instance-type "$TYPE" --subnet-id "$SUBNET" \
  --security-group-ids "${SGS[@]}" --iam-instance-profile "Name=$NAME" "${OPTS[@]}" \
  --metadata-options HttpTokens=required,HttpEndpoint=enabled \
  --block-device-mappings "DeviceName=$ROOT_DEVICE,Ebs={VolumeSize=$ROOT_GB,VolumeType=gp3,DeleteOnTermination=true}" \
  --user-data "file://$USERDATA_PATH" --query 'Instances[0].InstanceId' \
  --tag-specifications "ResourceType=instance,Tags=[{Key=Name,Value=$NAME},{$TAG}]")
log "started $ID. Bootstrap log on the instance: /var/log/6529-ai-bootstrap.log"
if [ "$NETWORK" = on ]; then
  log "its contact addresses, for the next instances' PROVIDERS: sudo /opt/6529-ai/bin/6529-ai-cli --data /opt/6529-ai network"
fi
echo "$ID"
