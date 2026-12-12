//! Tree URDF forward kinematics. Inputs are active joint positions in radians or metres.
mod pose;
use anyhow::{Context, Result, bail, ensure};
pub use pose::Pose;
use roxmltree::Node;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct JointLimits {
    pub bounds: Option<[f64; 2]>,
    pub velocity: Option<f64>,
}

#[derive(Debug, Clone, Copy)]
pub struct TipGeometry {
    pub aperture_mm: f64,
    /// Signed B - A displacement in base Y and Z, assuming closure along base X.
    pub lateral_mm: [f64; 2],
}

#[derive(Debug)]
enum Motion {
    Fixed,
    Rotation,
    Translation,
}

#[derive(Debug)]
struct Joint {
    parent: String,
    origin: Pose,
    axis: [f64; 3],
    motion: Motion,
    // Resolves a cascade to a single active joint, independently of link order.
    driver: String,
    multiplier: f64,
    offset: f64,
}

#[derive(Debug)]
pub struct Urdf {
    root: String,
    by_child: BTreeMap<String, Joint>,
    pub active_joints: BTreeMap<String, JointLimits>,
}

fn attr<'a>(n: Node<'a, '_>, key: &str) -> Result<&'a str> {
    n.attribute(key)
        .filter(|v| !v.is_empty())
        .with_context(|| format!("{} requires {key}", n.tag_name().name()))
}

fn child<'a, 'b>(n: Node<'a, 'b>, name: &str) -> Option<Node<'a, 'b>> {
    n.children().find(|v| v.has_tag_name(name))
}

fn number(s: &str) -> Result<f64> {
    let x = s.parse::<f64>()?;
    ensure!(x.is_finite(), "non-finite URDF value");
    Ok(x)
}

fn vector(s: &str) -> Result<[f64; 3]> {
    s.split_whitespace()
        .map(number)
        .collect::<Result<Vec<_>>>()?
        .try_into()
        .map_err(|_| anyhow::anyhow!("expected three components in '{s}'"))
}

impl Urdf {
    pub fn parse(xml: &str) -> Result<Self> {
        let doc = roxmltree::Document::parse(xml)?;
        let robot = doc.root_element();
        ensure!(robot.has_tag_name("robot"), "expected URDF robot");
        let mut links = BTreeSet::new();
        for n in robot.children().filter(|n| n.has_tag_name("link")) {
            let link = attr(n, "name")?;
            ensure!(links.insert(link), "duplicate link {link}");
        }
        let mut names = BTreeSet::new();
        let mut active_joints = BTreeMap::new();
        let mut by_child = BTreeMap::new();
        let mut mimics = BTreeMap::new();
        for n in robot.children().filter(|n| n.has_tag_name("joint")) {
            let name = attr(n, "name")?;
            ensure!(names.insert(name), "duplicate joint {name}");
            let endpoint = |key| -> Result<&str> {
                let link = attr(
                    child(n, key).with_context(|| format!("{name} missing {key}"))?,
                    "link",
                )?;
                ensure!(links.contains(link), "{name} unknown {key} link {link}");
                Ok(link)
            };
            let parent = endpoint("parent")?;
            let link = endpoint("child")?;
            let kind = attr(n, "type")?;
            let motion = match kind {
                "fixed" => Motion::Fixed,
                "revolute" | "continuous" => Motion::Rotation,
                "prismatic" => Motion::Translation,
                _ => bail!("unsupported joint {name} type {kind}"),
            };
            let origin = child(n, "origin");
            let coord = |k| vector(origin.and_then(|o| o.attribute(k)).unwrap_or("0 0 0"));
            let origin = Pose::origin(coord("xyz")?, coord("rpy")?);
            let mut axis = [1., 0., 0.];
            if !matches!(motion, Motion::Fixed) {
                if let Some(a) = child(n, "axis") {
                    axis = vector(attr(a, "xyz")?)?;
                    let [x, y, z] = axis;
                    let norm = (x * x + y * y + z * z).sqrt();
                    ensure!(norm > 0. && norm.is_finite(), "invalid axis for {name}");
                    axis = axis.map(|v| v / norm);
                }
                if child(n, "mimic").is_none() {
                    let limit = child(n, "limit");
                    let value = |k| limit.and_then(|l| l.attribute(k)).map(number).transpose();
                    let bounds = match (value("lower")?, value("upper")?) {
                        _ if kind == "continuous" => None,
                        (Some(lo), Some(hi)) if lo <= hi => Some([lo, hi]),
                        (None, None) => None,
                        _ => bail!("invalid bounds for {name}"),
                    };
                    let velocity = value("velocity")?;
                    ensure!(
                        velocity.is_none_or(|v| v >= 0.),
                        "invalid velocity for {name}"
                    );
                    active_joints.insert(name.to_owned(), JointLimits { bounds, velocity });
                }
            }
            let mut joint = Joint {
                parent: parent.into(),
                origin,
                axis,
                motion,
                driver: name.into(),
                multiplier: 1.,
                offset: 0.,
            };
            if let Some(m) = child(n, "mimic") {
                ensure!(kind != "fixed", "fixed joint {name} cannot mimic");
                joint.driver = attr(m, "joint")?.into();
                joint.multiplier = number(m.attribute("multiplier").unwrap_or("1"))?;
                joint.offset = number(m.attribute("offset").unwrap_or("0"))?;
                mimics.insert(name, link);
            }
            ensure!(
                by_child.insert(link.to_owned(), joint).is_none(),
                "multiple parents for link {link}"
            );
        }
        let mut roots = links.iter().copied().filter(|l| !by_child.contains_key(*l));
        let root = roots.next().context("link cycle or missing root")?;
        ensure!(roots.next().is_none(), "multiple root links");
        let mut connected = BTreeSet::from([root]);
        for mut link in links {
            let mut path = BTreeSet::new();
            while !connected.contains(link) {
                ensure!(path.insert(link), "link cycle at {link}");
                link = &by_child[link].parent;
            }
            connected.extend(path);
        }
        // A valid link tree can still contain a cycle in the mimic graph.
        for &link in mimics.values() {
            let mut visited = BTreeSet::new();
            let mut joint = &by_child[link];
            let (mut scale, mut offset) = (joint.multiplier, joint.offset);
            while let Some(&src) = mimics.get(joint.driver.as_str()) {
                ensure!(visited.insert(src), "mimic cycle at {}", joint.driver);
                joint = &by_child[src];
                offset += scale * joint.offset;
                scale *= joint.multiplier;
            }
            ensure!(
                active_joints.contains_key(&joint.driver),
                "unknown or fixed mimic driver {}",
                joint.driver
            );
            let driver = joint.driver.clone();
            let j = by_child.get_mut(link).unwrap();
            j.driver = driver;
            j.multiplier = scale;
            j.offset = offset;
        }
        Ok(Self {
            root: root.into(),
            by_child,
            active_joints,
        })
    }

    /// Only drivers on this link's path (including mimic dependencies) are required.
    pub fn pose(&self, link: &str, q: &BTreeMap<&str, f64>) -> Result<Pose> {
        let mut link = link;
        let mut path = Vec::new();
        while link != self.root {
            let joint = self
                .by_child
                .get(link)
                .with_context(|| format!("unknown link {link}"))?;
            path.push(joint);
            link = &joint.parent;
        }
        let mut pose = Pose::IDENTITY;
        for j in path.into_iter().rev() {
            pose = pose.then(j.origin);
            if matches!(j.motion, Motion::Fixed) {
                continue;
            }
            let v = q
                .get(j.driver.as_str())
                .with_context(|| format!("missing joint {}", j.driver))?;
            let x = j.multiplier * v + j.offset;
            ensure!(x.is_finite(), "invalid joint {}", j.driver);
            let motion = match j.motion {
                Motion::Rotation => Pose::rotate(j.axis, x),
                Motion::Translation => Pose {
                    position_m: j.axis.map(|a| a * x),
                    ..Pose::IDENTITY
                },
                Motion::Fixed => unreachable!(),
            };
            pose = pose.then(motion);
        }
        Ok(pose)
    }

    pub fn tips(&self, [a, b]: [&str; 2], q: &BTreeMap<&str, f64>) -> Result<TipGeometry> {
        let a = self.pose(a, q)?.position_m;
        let b = self.pose(b, q)?.position_m;
        let [x, y, z] = std::array::from_fn(|i| b[i] - a[i]);
        Ok(TipGeometry {
            aperture_mm: (x * x + y * y + z * z).sqrt() * 1000.,
            lateral_mm: [y * 1000., z * 1000.],
        })
    }
}
