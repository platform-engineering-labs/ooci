# Serving a store

How to put a private bucket behind HTTPS so that it is a registry that `docker pull` and the
rest read, in AWS, Google Cloud and Azure. Each was set up as written here and pulled from
with real clients on 2026-12-31: what was shown, and what was not, is said for each.

The bucket stays private in all three. What serves it reads it with an identity of its own,
and nobody else does.

## What a front end must do

ooci writes the objects so that a front end has little to do. Four things are needed by every
client:

1. **Serve each object as it is, with the `Content-Type` and `Cache-Control` it was written
   with.** All three do, with nothing set.
2. **Answer `/v2/` with 200.** ooci writes an object at the key `v2/` for this, and all three
   serve it for that path. Podman and crane refuse a registry whose `/v2/` is not 200; Docker
   and containerd do not mind.
3. **Answer 404 for an object that is not there.** A client that asks for what refers to an
   image falls back to a tag when it gets 404, and not when it gets 403. A bucket answers 403
   for a missing object to a reader that may not list it: so the identity that reads the
   bucket is given listing as well as reading.
4. **Compress nothing on the way.** A manifest's digest is of its bytes. Compression is off
   where nothing is said in Google Cloud and Azure, and is turned off in AWS.

A path has a colon in it, `…/blobs/sha256:<hex>`. All three fetch it as written, and as
`sha256%3A<hex>` too.

One thing more is needed by one client. **Apple's `container` refuses a registry that does
not send `Docker-Content-Digest` with a manifest.** Docker, podman, containerd, skopeo and
crane do without it. A bucket cannot send that header, but ooci writes every manifest with
its digest as the metadata `dockercontentdigest`, and a bucket sends an object's metadata
back as a header of its own:

| Store | The header it sends |
|---|---|
| S3 | `x-amz-meta-dockercontentdigest` |
| Google Cloud Storage | `x-goog-meta-dockercontentdigest` |
| Azure Blob Storage | `x-ms-meta-dockercontentdigest` |

So one rule in the front end, which copies that header to `Docker-Content-Digest`, is all
that is needed, where the front end has such a rule. AWS and Azure have one. Google Cloud's
load balancer does not.

- **The header must be right or not there.** Docker and containerd check it where it is
  sent, and fail on one that is not the digest. A rule that sends anything else breaks the
  clients that needed no rule.
- **The name has no hyphen and no underscore** because Azure's metadata takes no hyphen and
  Azure Front Door's rules take no underscore.
- A store that an earlier ooci published to has manifests without the metadata. Publishing
  again writes the tags again with it. A manifest under its digest is not written again: it
  is deleted first.

| | AWS | Google Cloud | Azure |
|---|---|---|---|
| Docker, podman, containerd, skopeo, crane pull | shown | shown | shown |
| Apple's `container` pulls | shown, with a function | no rule for it: see below | shown, with a rule |
| A signature is verified by `notation` | shown | not tried | not tried |
| What it costs with nothing pulled, about | nothing | $18 a month | $35 a month |

A registry is the whole of a host: `/v2/` is at its top. So each of these is a hostname of
its own, and not a path under another site.

## AWS: S3 behind CloudFront

What there is: a private bucket, a CloudFront distribution with the bucket as its origin, an
origin access control, and a bucket policy that lets the distribution read and list.

```sh
BUCKET=my-registry
REGION=us-west-2

aws s3api create-bucket --bucket $BUCKET \
  --create-bucket-configuration LocationConstraint=$REGION
aws s3api put-public-access-block --bucket $BUCKET \
  --public-access-block-configuration \
  BlockPublicAcls=true,IgnorePublicAcls=true,BlockPublicPolicy=true,RestrictPublicBuckets=true

OAC=$(aws cloudfront create-origin-access-control \
  --origin-access-control-config \
  Name=$BUCKET,SigningProtocol=sigv4,SigningBehavior=always,OriginAccessControlOriginType=s3 \
  --query OriginAccessControl.Id --output text)
```

The distribution, as `distribution.json`. Compression is off, and only GET and HEAD are
taken. The cache policy here is the managed `CachingDisabled`, which is the simple choice for
a first try: one that follows the origin's `Cache-Control` is what a registry in use wants,
since ooci marks everything named by a digest as never changing and every tag as `no-cache`.

```json
{
  "CallerReference": "my-registry-1",
  "Comment": "my-registry",
  "Enabled": true,
  "Origins": { "Quantity": 1, "Items": [{
    "Id": "s3",
    "DomainName": "my-registry.s3.us-west-2.amazonaws.com",
    "OriginAccessControlId": "<the id of the origin access control>",
    "S3OriginConfig": { "OriginAccessIdentity": "" }
  }]},
  "DefaultCacheBehavior": {
    "TargetOriginId": "s3",
    "ViewerProtocolPolicy": "https-only",
    "Compress": false,
    "AllowedMethods": { "Quantity": 2, "Items": ["GET", "HEAD"],
                        "CachedMethods": { "Quantity": 2, "Items": ["GET", "HEAD"] } },
    "CachePolicyId": "4135ea2d-6df8-44a3-9df3-4b5a84be39ad"
  },
  "PriceClass": "PriceClass_100",
  "HttpVersion": "http2"
}
```

```sh
aws cloudfront create-distribution --distribution-config file://distribution.json \
  --query 'Distribution.[Id,DomainName,ARN]' --output text
```

The bucket policy, with the distribution's ARN. The second statement is what makes a missing
object 404:

```json
{
  "Version": "2012-10-17",
  "Statement": [
    { "Sid": "CloudFrontReads", "Effect": "Allow",
      "Principal": { "Service": "cloudfront.amazonaws.com" },
      "Action": "s3:GetObject", "Resource": "arn:aws:s3:::my-registry/*",
      "Condition": { "StringEquals": { "AWS:SourceArn": "<the distribution's ARN>" } } },
    { "Sid": "CloudFrontSeesWhatIsMissing", "Effect": "Allow",
      "Principal": { "Service": "cloudfront.amazonaws.com" },
      "Action": "s3:ListBucket", "Resource": "arn:aws:s3:::my-registry",
      "Condition": { "StringEquals": { "AWS:SourceArn": "<the distribution's ARN>" } } }
  ]
}
```

A name of your own for it is an alias on the distribution with a certificate from ACM in
`us-east-1`, and a DNS record to the distribution: as for any CloudFront distribution.

### For Apple's `container`

A CloudFront function on the viewer response of the default behaviour:

```js
function handler(event) {
    var response = event.response;
    var said = response.headers['x-amz-meta-dockercontentdigest'];
    if (said) {
        response.headers['docker-content-digest'] = { value: said.value };
    }
    return response;
}
```

```sh
aws cloudfront create-function --name my-registry-digest \
  --function-config '{"Comment":"Docker-Content-Digest from a manifest","Runtime":"cloudfront-js-2.0"}' \
  --function-code fileb://digest.js
aws cloudfront publish-function --name my-registry-digest --if-match <the ETag it gave>
```

and in the distribution's `DefaultCacheBehavior`:

```json
"FunctionAssociations": { "Quantity": 1, "Items": [
  { "FunctionARN": "<the function's ARN>", "EventType": "viewer-response" } ] }
```

### Shown

Docker, podman, containerd, skopeo and crane pull an image that ooci published, by tag and by
digest, and take their own platform from an index. Apple's `container` pulls and runs it with
the function. `notation` verifies a signature that ooci made, by the list of what refers to
the image and, with that not there, by the tag clients fall back to.

## Google Cloud: Cloud Storage behind an Application Load Balancer

What there is: a private bucket, a backend bucket, a URL map, a target HTTPS proxy with a
certificate, a global address and a forwarding rule. Cloud CDN is not needed, and was not on.

```sh
PROJECT=my-project
BUCKET=my-registry
HOST=registry.example.com

gcloud storage buckets create gs://$BUCKET --project $PROJECT --location us-west1 \
  --uniform-bucket-level-access --public-access-prevention

gcloud compute backend-buckets create registry --project $PROJECT \
  --gcs-bucket-name=$BUCKET --no-enable-cdn
gcloud compute url-maps create registry --project $PROJECT \
  --default-backend-bucket=registry
gcloud compute addresses create registry --project $PROJECT --global --ip-version=IPV4
gcloud compute ssl-certificates create registry --project $PROJECT --global --domains=$HOST
gcloud compute target-https-proxies create registry --project $PROJECT \
  --url-map=registry --ssl-certificates=registry
gcloud compute forwarding-rules create registry --project $PROJECT --global \
  --load-balancing-scheme=EXTERNAL_MANAGED --address=registry \
  --target-https-proxy=registry --ports=443
```

The load balancer reads the bucket as a service account that Google makes when the backend
bucket is made. It is given `roles/storage.objectViewer`, which has listing as well as
reading, so a missing object is 404:

```sh
NUMBER=$(gcloud projects describe $PROJECT --format='value(projectNumber)')
gcloud storage buckets add-iam-policy-binding gs://$BUCKET \
  --member="serviceAccount:service-$NUMBER@https-lb.iam.gserviceaccount.com" \
  --role=roles/storage.objectViewer
```

`$HOST` is given an A record to the address. The certificate is Google's to issue, which it
does once the name leads to the address: that took about fifteen minutes.

- Compression is off where nothing is said (`compressionMode` of the backend bucket).
- **A new load balancer answers 502 now and then for its first minutes.** It stops.

### For Apple's `container`

**There is no rule for it.** The load balancer sends `x-goog-meta-dockercontentdigest` on to
the client, but nothing in its configuration copies one response header to another: a custom
response header there takes a fixed value or one of a few things about the client. Google's
own way to change a response is a plugin of code on the load balancer (Service Extensions),
which was not tried.

What there is to do instead:

- **Put a CDN that has such a rule in front of the load balancer**, and have it copy
  `x-goog-meta-dockercontentdigest` to `Docker-Content-Digest`. CloudFront does it with the
  function above, reading that header. Cloudflare's documentation has a response header rule
  that sets a header from an expression over the response's headers. Neither was tried in
  front of Google Cloud.
- **Hand the image over as a file.** `container image load` takes the tar that ooci saves,
  and needs no registry.

### Shown

Docker, podman, containerd, skopeo and crane pull an image that ooci published to the
bucket. Apple's `container` is refused, for the header. Signatures were not tried here.

## Azure: Blob Storage behind Front Door

What there is: a storage account with a container, with anonymous access off; a Front Door
profile of the Standard tier with an identity of its own; an endpoint, an origin group, an
origin and a route; and the identity given reading of the container.

A registry may be a path inside a container: the route's origin path is where it begins. Here
it is the container `registry` itself.

```sh
GROUP=my-group
ACCOUNT=myregistry
PROFILE=my-registry

az afd profile create -g $GROUP --profile-name $PROFILE \
  --sku Standard_AzureFrontDoor --identity '{type:SystemAssigned}'

IDENTITY=$(az afd profile show -g $GROUP --profile-name $PROFILE \
  --query identity.principalId -o tsv)
SCOPE=$(az storage account show -g $GROUP -n $ACCOUNT --query id -o tsv)/blobServices/default/containers/registry
az role assignment create --assignee-object-id $IDENTITY \
  --assignee-principal-type ServicePrincipal \
  --role "Storage Blob Data Reader" --scope $SCOPE

az afd endpoint create -g $GROUP --profile-name $PROFILE \
  --endpoint-name registry --enabled-state Enabled

az afd origin-group create -g $GROUP --profile-name $PROFILE --origin-group-name blob \
  --probe-request-type HEAD --probe-protocol Https --probe-interval-in-seconds 120 \
  --probe-path /registry/v2/ \
  --sample-size 4 --successful-samples-required 2 --additional-latency-in-milliseconds 50 \
  --authentication "{type:SystemAssignedIdentity,scope:'https://storage.azure.com/.default'}"

az afd origin create -g $GROUP --profile-name $PROFILE --origin-group-name blob \
  --origin-name blob --host-name $ACCOUNT.blob.core.windows.net \
  --origin-host-header $ACCOUNT.blob.core.windows.net \
  --priority 1 --weight 1000 --enabled-state Enabled --http-port 80 --https-port 443

az afd route create -g $GROUP --profile-name $PROFILE --endpoint-name registry \
  --route-name default --origin-group blob \
  --supported-protocols Https --forwarding-protocol HttpsOnly \
  --link-to-default-domain Enabled --https-redirect Disabled \
  --origin-path /registry --patterns-to-match "/*"
```

- The endpoint has a hostname of Azure's, with a certificate, so it is tried before any name
  of your own is given it. A name of your own is a custom domain on the profile.
- Caching and compression are both off for a route where nothing is said. They are left off
  here: with caching on, Front Door keeps what has no `Cache-Control` for days, and does not
  keep what is `no-cache`, which is what ooci writes on a tag.
- **A new profile answers 404 with a page of Azure's for about fifteen minutes**, and a
  change to a rule takes ten or more to be seen. Nothing is wrong: it has not arrived yet.
- A missing blob is 404 with the reading role alone.
- Azure advises against a blob whose name ends in `/`. The one at `v2/` is written, read and
  served: the storage account here has a flat namespace, and one with a hierarchical
  namespace was not tried.

### For Apple's `container`

A rule set on the route, with one rule that overwrites the response header from the one the
blob sends. The `az afd rule` command did not take this action when it was tried, so it is
written through the management API:

```sh
SUB=$(az account show --query id -o tsv)
BASE="https://management.azure.com/subscriptions/$SUB/resourceGroups/$GROUP/providers/Microsoft.Cdn/profiles/$PROFILE"
V="api-version=2024-02-01"

az afd rule-set create -g $GROUP --profile-name $PROFILE --rule-set-name digest

az rest --method put --url "$BASE/ruleSets/digest/rules/digest?$V" --body '{
  "properties": {
    "order": 1,
    "conditions": [],
    "actions": [{
      "name": "ModifyResponseHeader",
      "parameters": {
        "typeName": "DeliveryRuleHeaderActionParameters",
        "headerAction": "Overwrite",
        "headerName": "Docker-Content-Digest",
        "value": "{http_resp_header_x-ms-meta-dockercontentdigest}"
      }
    }],
    "matchProcessingBehavior": "Continue"
  }
}'

RULES=$(az rest --method get --url "$BASE/ruleSets/digest?$V" --query id -o tsv)
az rest --method patch --url "$BASE/afdEndpoints/registry/routes/default?$V" \
  --body "{\"properties\":{\"ruleSets\":[{\"id\":\"$RULES\"}]}}"
```

- **The name in the rule has letters, digits and hyphens only.** With a name that has an
  underscore in it, Front Door does not put the header's value there: it sends the rule's own
  text, `{http_resp_header_…}`, as the header, and Docker and containerd then fail. That is
  why the metadata's name is one word.
- An object that has no such metadata, a blob of a layer or a list of tags, is sent with the
  header and nothing in it. Docker, podman, containerd, skopeo, crane and Apple's `container`
  all pull with that so.

### Shown

Docker, podman, containerd, skopeo and crane pull an image that ooci published to the
container. Apple's `container` pulls and runs it with the rule. Signatures were not tried
here.

## Any other server

A directory that ooci published to, served by a web server, is a registry too, with three
things for the server to do that a bucket does by itself: answer `/v2/` with 200 and `{}`,
since a directory cannot hold an object of that name; send a manifest with the media type
that is in it, since a directory keeps none; and, for Apple's `container`, send its digest.
`spikes/static-store/serve.py` is a server that does the first two.
